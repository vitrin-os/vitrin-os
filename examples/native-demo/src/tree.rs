// SPDX-License-Identifier: Apache-2.0
//! egui's AccessKit `TreeUpdate`, turned into a `canonical_v1` payload.
//!
//! egui emits a whole tree every pass (`egui::Context::run_ui` fills
//! `PlatformOutput::accesskit_update` with every node it built, the root
//! included), so each update is converted on its own: nothing is carried
//! from one pass to the next, and a pass that builds the same widgets
//! produces the same bytes. That is the property P2.5.4's acceptance checks
//! over 100 repaints.
//!
//! What crosses over, and why each choice is the one it is:
//!
//! - **Ids** are the payload's own, `1..=n` in depth-first pre-order from the
//!   root. Page 12 asks only that they be nonzero and strictly ascending; the
//!   core assigns the ids it serves. Pre-order makes them a function of the
//!   tree's shape alone.
//! - **`source_key`** is the AccessKit `NodeId`'s eight bytes, little-endian.
//!   egui derives a widget's `NodeId` from its `egui::Id`, a hash of where
//!   the widget sits in the UI, so the key lives exactly as long as the
//!   widget does: the "same object" evidence page 15 asks a client for.
//! - **Roles** are matched by variant name. Page 12 makes `node_role`
//!   AccessKit's `Role`, one to one, by name. egui 0.35 is built on AccessKit
//!   0.24, the repository's schema pin is 0.25.2, and a name is what survives
//!   between the two: a 0.24 role the pin no longer has becomes `unknown`,
//!   never a different role.
//! - **Names** are computed the way an AccessKit consumer computes them,
//!   because egui leaves most of them implicit: a node's own `label`, else
//!   the names of the nodes it is `labelled_by`, else (for a `Label`, whose
//!   text egui stores as its `value`) its value.
//! - **Bounds** are AccessKit's, scaled by the root's transform (egui sets
//!   one, the pixels-per-point scale), floored at the origin and ceiled at
//!   the far edge so a fractional rectangle covers every pixel it touches.

use std::collections::{BTreeMap, HashMap};

use accesskit::{NodeId, Role, Toggled, TreeUpdate};
use egui::accesskit;
use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};
use vitrin_protocol::tree::{Bounds, Node, Tree};

/// Page 12's bound on a string property, in bytes.
const MAX_STRING: usize = 4096;

/// The `node_role` value an AccessKit role carries, by variant name.
pub fn role_value(role: Role) -> u32 {
    let name = format!("{role:?}");
    NodeRole::ALL
        .iter()
        .find(|r| format!("{r:?}") == name)
        .map_or(NodeRole::Unknown as u32, |r| *r as u32)
}

/// The `source_key` a widget has in every tree the app writes.
pub fn source_key(id: NodeId) -> Vec<u8> {
    id.0.to_le_bytes().to_vec()
}

/// Converts one egui pass's update. `None` when the update names no root,
/// which egui never sends; an app that did would describe nothing.
pub fn convert(update: &TreeUpdate) -> Option<Tree> {
    let root = update.tree.as_ref()?.root;
    let nodes: HashMap<NodeId, &accesskit::Node> =
        update.nodes.iter().map(|(id, node)| (*id, node)).collect();
    nodes.get(&root)?;

    // Depth-first pre-order, iterative: a node is placed the first time it
    // is reached, under the parent that reached it. A node listed as a child
    // twice keeps its first place, so the payload is a tree whatever the
    // update says.
    let mut order: Vec<NodeId> = Vec::new();
    let mut parent: HashMap<NodeId, NodeId> = HashMap::new();
    let mut index: HashMap<NodeId, u32> = HashMap::new();
    let mut stack: Vec<(NodeId, Option<NodeId>)> = vec![(root, None)];
    while let Some((id, from)) = stack.pop() {
        if index.contains_key(&id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else { continue };
        index.insert(id, order.len() as u32 + 1);
        order.push(id);
        if let Some(p) = from {
            parent.insert(id, p);
        }
        for child in node.children().iter().rev() {
            stack.push((*child, Some(id)));
        }
    }

    // The root's transform is egui's pixels-per-point; no other node has one.
    let scale = nodes[&root].transform().map_or(1.0, |t| t.as_coeffs()[0]);

    let mut tree = Tree {
        root: 1,
        nodes: BTreeMap::new(),
    };
    for id in &order {
        let node = nodes[id];
        let mut properties = BTreeMap::new();
        if let Some(name) = name_of(node, &nodes) {
            properties.insert(NodeProperty::Name as u32, clamp(&name));
        }
        if let Some(description) = node.description().filter(|d| !d.is_empty()) {
            properties.insert(NodeProperty::Description as u32, clamp(description));
        }
        if node.role() != Role::Label {
            if let Some(value) = node.value() {
                properties.insert(NodeProperty::Value as u32, clamp(value));
            }
        }
        for (property, count) in [
            (NodeProperty::PositionInSet, node.position_in_set()),
            (NodeProperty::SizeOfSet, node.size_of_set()),
        ] {
            if let Some(n) = count.and_then(|n| u32::try_from(n).ok()) {
                properties.insert(property as u32, n.to_le_bytes().to_vec());
            }
        }
        properties.insert(NodeProperty::SourceKey as u32, source_key(*id));

        let children = node
            .children()
            .iter()
            .filter(|c| parent.get(c) == Some(id))
            .map(|c| index[c])
            .collect();

        tree.nodes.insert(
            index[id],
            Node {
                role: role_value(node.role()),
                bounds: node.bounds().map(|r| {
                    let x0 = (r.x0 * scale).floor();
                    let y0 = (r.y0 * scale).floor();
                    let x1 = (r.x1 * scale).ceil().max(x0);
                    let y1 = (r.y1 * scale).ceil().max(y0);
                    Bounds {
                        x: x0 as i32,
                        y: y0 as i32,
                        width: (x1 - x0) as u32,
                        height: (y1 - y0) as u32,
                    }
                }),
                states: states_of(node, update.focus == *id),
                children,
                properties,
            },
        );
    }
    Some(tree)
}

/// The accessible name, as an AccessKit consumer computes it.
fn name_of(node: &accesskit::Node, nodes: &HashMap<NodeId, &accesskit::Node>) -> Option<String> {
    if let Some(label) = node.label().filter(|l| !l.is_empty()) {
        return Some(label.to_owned());
    }
    let from: Vec<&str> = node
        .labelled_by()
        .iter()
        .filter_map(|id| nodes.get(id))
        .filter_map(|n| n.label().or(n.value()))
        .filter(|s| !s.is_empty())
        .collect();
    if !from.is_empty() {
        return Some(from.join(" "));
    }
    if node.role() == Role::Label {
        return node.value().filter(|v| !v.is_empty()).map(str::to_owned);
    }
    None
}

/// Page 12's states table, for what egui sets. Implied states go with the
/// state that implies them.
fn states_of(node: &accesskit::Node, focused: bool) -> Vec<u32> {
    let mut states = Vec::new();
    let mut add = |s: NodeState| states.push(s as u32);
    if focused {
        add(NodeState::Focused);
    }
    if node.is_disabled() {
        add(NodeState::Disabled);
    }
    if node.is_read_only() {
        add(NodeState::ReadOnly);
    }
    if node.is_required() {
        add(NodeState::Required);
    }
    if node.is_hidden() {
        add(NodeState::Hidden);
    }
    match node.toggled() {
        Some(Toggled::False) => add(NodeState::Checkable),
        Some(Toggled::True) => {
            add(NodeState::Checkable);
            add(NodeState::Checked);
        }
        Some(Toggled::Mixed) => {
            add(NodeState::Checkable);
            add(NodeState::Mixed);
        }
        None => {}
    }
    match node.is_expanded() {
        Some(false) => add(NodeState::Expandable),
        Some(true) => {
            add(NodeState::Expandable);
            add(NodeState::Expanded);
        }
        None => {}
    }
    match node.is_selected() {
        Some(false) => add(NodeState::Selectable),
        Some(true) => {
            add(NodeState::Selectable);
            add(NodeState::Selected);
        }
        None => {}
    }
    states.sort_unstable();
    states.dedup();
    states
}

/// A string property's bytes: no NUL, at most [`MAX_STRING`] bytes, cut on a
/// character boundary.
fn clamp(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| *c != '\0').collect();
    let mut end = s.len().min(MAX_STRING);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.as_bytes()[..end].to_vec()
}

/// FNV-1a 64 of a payload: the digest the shim's ledger prints for every
/// tree (`shim/src/semantic.c`, `vitrin_semantic_digest`), so the app's line
/// and the shim's line about one tree compare as strings.
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_controls_roles_are_in_the_pinned_vocabulary() {
        // P2.5.4: "THIS MUST BE VERIFIED AT TASK START against the pinned
        // egui version's actual role/property coverage for the demo's four
        // controls". egui 0.35 gives a TextEdit `TextInput` and a Button
        // `Button` (egui/src/response.rs), its field labels `Label`, and its
        // root `Window`.
        for (role, want) in [
            (Role::TextInput, NodeRole::TextInput),
            (Role::Button, NodeRole::Button),
            (Role::Label, NodeRole::Label),
            (Role::Window, NodeRole::Window),
        ] {
            assert_eq!(role_value(role), want as u32, "{role:?}");
        }
    }

    #[test]
    fn a_text_input_is_named_by_its_label_and_a_label_by_its_value() {
        let mut root = accesskit::Node::new(Role::Window);
        root.set_children(vec![NodeId(2), NodeId(3)]);
        let mut label = accesskit::Node::new(Role::Label);
        label.set_value("Email");
        let mut input = accesskit::Node::new(Role::TextInput);
        input.push_labelled_by(NodeId(2));
        input.set_value("ada@example.org");
        let update = TreeUpdate {
            nodes: vec![(NodeId(1), root), (NodeId(2), label), (NodeId(3), input)],
            tree: Some(accesskit::Tree::new(NodeId(1))),
            tree_id: accesskit::TreeId::ROOT,
            focus: NodeId(3),
        };
        let tree = convert(&update).unwrap();
        let bytes = tree.encode();
        let back = Tree::decode(&bytes).expect("the strict reader takes it");
        let name = |id: u32| {
            back.nodes[&id]
                .properties
                .get(&(NodeProperty::Name as u32))
                .cloned()
        };
        assert_eq!(name(2).as_deref(), Some(&b"Email"[..]));
        assert_eq!(name(3).as_deref(), Some(&b"Email"[..]));
        assert!(!back.nodes[&2]
            .properties
            .contains_key(&(NodeProperty::Value as u32)));
        assert_eq!(
            back.nodes[&3]
                .properties
                .get(&(NodeProperty::Value as u32))
                .map(Vec::as_slice),
            Some(&b"ada@example.org"[..])
        );
        assert_eq!(back.nodes[&3].states, vec![NodeState::Focused as u32]);
        assert_eq!(back.nodes[&1].children, vec![2, 3]);
    }
}
