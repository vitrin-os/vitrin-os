// SPDX-License-Identifier: MPL-2.0
//! What names a node: the text that tells an observer *which* "Delete" this
//! is (GHSA-xrf2-jw24-f5hh).
//!
//! An app may keep a toolkit object and draw another element into it. A
//! virtual list draws the next row into the elements of a row that scrolled
//! out; a framework that patches a list by index does it on every insert.
//! The object is the same, so its source key and role are, and node identity
//! carries the id; the button moved nowhere and is still called "Delete". An
//! agent that observed "Delete" beside "Row 5" would press it beside "Row 4".
//! Nothing on the button's own record says so. What changed is the text that
//! named it.
//!
//! So each node has a **naming**, and a node whose naming changed between
//! two trees is stale ([`Invalidation::Naming`](super::epoch::Invalidation)).
//! It is made of:
//!
//! 1. the node's own name;
//! 2. the name of every ancestor;
//! 3. the text of every heading that is a child of an ancestor: the title of
//!    the pane or section the node is in;
//! 4. all the text of every **item** the node is or is in. An item is a node
//!    whose role says it is one of several alike or a unit of its own (a
//!    row, a list item, an option, a dialog: [`is_item`]), or a container
//!    with a sibling of the same role whose children have the same roles, in
//!    the same order: a list built of plain containers.
//!
//! A node's text is its name and its value, and its children's. The value of
//! a node that takes typed text is left out, since it is what the user put
//! there, and so is a range's (a progress bar's, a slider's), which is a
//! reading and names nothing. A value too long for one record is in runs
//! ([`super::runs`]): they are left out with it, and they are no children a
//! container is told by, since their number follows the text's length. The names of the application, its windows and
//! its documents are left out of 1 and 2: a title counts unread mail or
//! names the current tab, and it would make every node in the view stale.
//!
//! **What it cannot see.** Text outside all four: a line of plain text that
//! names a button beside it, in a container that is no item. A clock beside
//! a button has the same shape, and counting it would leave the button
//! stale for as long as the clock runs. `docs/book/src/limits.md` says so.
//!
//! **A naming outlives its tree.** A `node:` grant keeps the naming its node
//! had when it was asked for, and covers the node only while the two are
//! equal ([`NodeTarget`](crate::grants::NodeTarget)). So a naming is a digest
//! of the text and not a number good for two trees.
//!
//! It errs towards stale. A row that gains a badge changes its text, and an
//! act aimed at it is refused and has to be observed again.

use std::collections::HashMap;

use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};
use vitrin_protocol::tree::{Node, Tree};

use super::epoch::is_text_target;
use super::runs::{in_runs, is_run};

/// Roles of a node that is one of several alike, or a unit of its own.
fn is_item(role: u32) -> bool {
    matches!(
        NodeRole::from_wire(role),
        Ok(NodeRole::Row
            | NodeRole::LayoutTableRow
            | NodeRole::ListItem
            | NodeRole::TreeItem
            | NodeRole::ListBoxOption
            | NodeRole::MenuListOption
            | NodeRole::MenuItem
            | NodeRole::Article
            | NodeRole::Comment
            | NodeRole::Alert
            | NodeRole::Dialog
            | NodeRole::AlertDialog)
    )
}

/// Roles of the surfaces a whole view hangs from.
fn is_surface(role: u32) -> bool {
    matches!(
        NodeRole::from_wire(role),
        Ok(NodeRole::Application
            | NodeRole::Window
            | NodeRole::Document
            | NodeRole::RootWebArea
            | NodeRole::Iframe
            | NodeRole::IframePresentational)
    )
}

/// Roles whose value is a reading on a range.
fn is_range(role: u32) -> bool {
    matches!(
        NodeRole::from_wire(role),
        Ok(NodeRole::ProgressIndicator
            | NodeRole::Meter
            | NodeRole::Slider
            | NodeRole::SpinButton
            | NodeRole::ScrollBar
            | NodeRole::Splitter)
    )
}

fn property(node: &Node, id: NodeProperty) -> &[u8] {
    node.properties
        .get(&id.to_wire())
        .map_or(&[], Vec::as_slice)
}

/// What names one node, as a BLAKE3 digest: equal for equal text, in any two
/// trees of any view, and never equal otherwise. An app chooses the text, so
/// the hash has to be one it cannot find collisions in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Naming([u8; 32]);

impl Naming {
    /// Nothing there: a node no text names.
    const NONE: Self = Self([0; 32]);

    /// A naming of its own for a fixture that has no tree.
    #[cfg(test)]
    pub fn for_test(text: &[u8]) -> Self {
        Self::text(text, &[], &[])
    }

    /// The digest of `name` and `value`, each with its length before it, and
    /// of `parts`, whose number comes first. `kind` keeps a node's text and
    /// its path apart.
    fn digest(kind: u8, name: &[u8], value: &[u8], parts: &[Self]) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&[kind]);
        for text in [name, value] {
            hasher.update(&(text.len() as u64).to_le_bytes());
            hasher.update(text);
        }
        hasher.update(&(parts.len() as u64).to_le_bytes());
        for part in parts {
            hasher.update(&part.0);
        }
        Self(*hasher.finalize().as_bytes())
    }

    /// A node's text: its name, its value and its children's texts.
    fn text(name: &[u8], value: &[u8], kids: &[Self]) -> Self {
        Self::digest(0, name, value, kids)
    }

    /// What `above` and a node's own name, headings and item text come to.
    fn path(above: Self, name: &[u8], headings: &[Self], item: Self) -> Self {
        if name.is_empty() && headings.is_empty() && item == Self::NONE {
            return above;
        }
        let mut parts = vec![above, item];
        parts.extend(headings);
        Self::digest(1, name, &[], &parts)
    }

    /// Every node's naming, by id. Costs the size of the tree, so it is
    /// worked out where the tree is prepared, off the event loop.
    pub(super) fn of(tree: &Tree) -> HashMap<u32, Self> {
        // Parents before their children, without recursion: a tree is as
        // deep as its app makes it.
        let mut order: Vec<(u32, Option<u32>)> = Vec::with_capacity(tree.nodes.len());
        if tree.nodes.contains_key(&tree.root) {
            order.push((tree.root, None));
        }
        let mut at = 0;
        while let Some(&(id, _)) = order.get(at) {
            order.extend(tree.nodes[&id].children.iter().map(|&c| (c, Some(id))));
            at += 1;
        }

        let mut text: HashMap<u32, Self> = HashMap::with_capacity(order.len());
        for &(id, _) in order.iter().rev() {
            let node = &tree.nodes[&id];
            let names_nothing = is_text_target(node.role) || is_range(node.role);
            let value: &[u8] = if names_nothing {
                &[]
            } else {
                property(node, NodeProperty::Value)
            };
            let name = property(node, NodeProperty::Name);
            let kids: Vec<Self> = node
                .children
                .iter()
                .filter(|c| !(names_nothing && is_run(&tree.nodes[c])))
                .map(|c| text[c])
                .filter(|&t| t != Self::NONE)
                .collect();
            // A node with no text of its own is its children's, so a wrapper
            // that comes or goes around one changes nothing.
            let own = match (name.is_empty() && value.is_empty(), kids.as_slice()) {
                (true, []) => Self::NONE,
                (true, &[only]) => only,
                _ => Self::text(name, value, &kids),
            };
            text.insert(id, own);
        }

        // Containers that repeat: more than one child of a parent with this
        // role and these children's roles.
        let elements = |id: &u32| {
            let node = &tree.nodes[id];
            let in_runs = in_runs(tree, node);
            let kids = node.children.iter().map(|c| &tree.nodes[c]);
            kids.filter(move |n| !(in_runs && is_run(n)))
        };
        let shape = |id: u32| {
            let kids: Vec<u32> = elements(&id).map(|n| n.role).collect();
            (tree.nodes[&id].role, kids)
        };
        let mut repeats: HashMap<u32, bool> = HashMap::new();
        for node in tree.nodes.values() {
            let mut count: HashMap<(u32, Vec<u32>), u32> = HashMap::new();
            let containers = || {
                node.children
                    .iter()
                    .filter(|c| elements(c).next().is_some())
            };
            for &c in containers() {
                *count.entry(shape(c)).or_default() += 1;
            }
            for &c in containers() {
                repeats.insert(c, count[&shape(c)] > 1);
            }
        }

        // What each node hands down to its children, and its own naming.
        let mut down: HashMap<u32, Self> = HashMap::with_capacity(order.len());
        let mut out = HashMap::with_capacity(order.len());
        for &(id, parent) in &order {
            let node = &tree.nodes[&id];
            let above = parent.map_or(Self::NONE, |p| down[&p]);
            let surface = is_surface(node.role);
            let name: &[u8] = if surface {
                &[]
            } else {
                property(node, NodeProperty::Name)
            };
            let item = !surface && (is_item(node.role) || repeats.get(&id) == Some(&true));
            let item = if item { text[&id] } else { Self::NONE };
            out.insert(id, Self::path(above, name, &[], item));
            let headings: Vec<Self> = node
                .children
                .iter()
                .filter(|c| tree.nodes[c].role == NodeRole::Heading.to_wire())
                .map(|c| text[c])
                .collect();
            down.insert(id, Self::path(above, name, &headings, item));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use NodeRole::{
        Button, Cell, Dialog, GenericContainer, Group, Heading, List, ListItem, Paragraph,
        ProgressIndicator, RootWebArea, Row, Section, Table, TextInput, TextRun, Window,
    };

    /// (depth, role, name, value) lines in preorder, ids from 1.
    type Spec = Vec<(usize, NodeRole, &'static str, &'static str)>;

    fn tree(spec: &Spec) -> Tree {
        let mut nodes: BTreeMap<u32, Node> = BTreeMap::new();
        let mut stack: Vec<u32> = Vec::new();
        for (i, &(depth, role, name, value)) in spec.iter().enumerate() {
            let id = i as u32 + 1;
            stack.truncate(depth);
            let mut node = Node {
                role: role.to_wire(),
                ..Node::default()
            };
            for (p, v) in [(NodeProperty::Name, name), (NodeProperty::Value, value)] {
                if !v.is_empty() {
                    node.properties.insert(p.to_wire(), v.as_bytes().to_vec());
                }
            }
            if let Some(p) = stack.last() {
                nodes.get_mut(p).unwrap().children.push(id);
            }
            nodes.insert(id, node);
            stack.push(id);
        }
        Tree { root: 1, nodes }
    }

    /// Whether line `at`'s naming differs between the two trees.
    fn renamed(old: &Spec, new: &Spec, at: usize) -> bool {
        let (old, new) = (tree(old), tree(new));
        let id = at as u32 + 1;
        Naming::of(&old)[&id] != Naming::of(&new)[&id]
    }

    /// `spec` with line `at`'s name and value replaced.
    fn with(spec: &Spec, at: usize, name: &'static str, value: &'static str) -> Spec {
        let mut out = spec.clone();
        (out[at].2, out[at].3) = (name, value);
        out
    }

    #[test]
    fn another_row_in_the_same_elements_renames_its_button() {
        let list: Spec = vec![
            (0, Window, "w", ""),
            (1, List, "", ""),
            (2, ListItem, "", ""),
            (3, TextRun, "", "Row 5"),
            (3, Button, "Delete", ""),
            (2, ListItem, "", ""),
            (3, TextRun, "", "Row 6"),
            (3, Button, "Delete", ""),
        ];
        let next = with(&list, 3, "", "Row 4");
        assert!(renamed(&list, &next, 4), "its own row");
        assert!(!renamed(&list, &next, 7), "not the row beside it");
        assert!(!renamed(&list, &next, 1), "nor the list");
    }

    #[test]
    fn a_table_rows_text_names_a_button_in_another_cell() {
        let table: Spec = vec![
            (0, Table, "", ""),
            (1, Row, "", ""),
            (2, Cell, "", "Ann"),
            (2, Cell, "", ""),
            (3, Button, "Remove", ""),
        ];
        assert!(renamed(&table, &with(&table, 2, "", "Bob"), 4));
    }

    #[test]
    fn containers_that_repeat_are_rows_whatever_their_role() {
        for role in [GenericContainer, Section, Group] {
            let list: Spec = vec![
                (0, Window, "w", ""),
                (1, role, "", ""),
                (2, TextRun, "", "Row 5"),
                (2, Button, "Delete", ""),
                (1, role, "", ""),
                (2, TextRun, "", "Row 6"),
                (2, Button, "Delete", ""),
            ];
            let next = with(&list, 2, "", "Row 4");
            assert!(renamed(&list, &next, 3), "{role:?}");
            assert!(!renamed(&list, &next, 6), "{role:?}");
        }
    }

    #[test]
    fn a_dialogs_text_and_a_panes_heading_name_the_buttons_in_them() {
        let dialog: Spec = vec![
            (0, Dialog, "Confirm", ""),
            (1, Group, "", ""),
            (2, Paragraph, "", "Delete draft.txt?"),
            (1, Group, "", ""),
            (2, Button, "Cancel", ""),
            (2, Button, "Delete", ""),
        ];
        let next = with(&dialog, 2, "", "Delete thesis.txt?");
        assert!(renamed(&dialog, &next, 5));
        let pane: Spec = vec![
            (0, Window, "w", ""),
            (1, Section, "", ""),
            (2, Heading, "Ann", ""),
            (2, Group, "", ""),
            (3, Button, "Delete contact", ""),
        ];
        assert!(renamed(&pane, &with(&pane, 2, "Bob", ""), 4));
        assert!(
            renamed(&pane, &with(&pane, 4, "Call", ""), 4),
            "its own name"
        );
        assert!(
            renamed(&pane, &with(&pane, 1, "Card", ""), 4),
            "an ancestor's"
        );
    }

    #[test]
    fn a_clock_a_title_and_what_a_user_typed_rename_nothing() {
        let page: Spec = vec![
            (0, Window, "Inbox (3)", ""),
            (1, RootWebArea, "Inbox (3)", ""),
            (2, Paragraph, "", "10:31:07"),
            (2, Button, "Play", ""),
            (2, ListItem, "", ""),
            (3, TextInput, "Note", "a"),
            (3, ProgressIndicator, "Upload", "10"),
            (3, Button, "Save", ""),
        ];
        assert!(!renamed(&page, &with(&page, 2, "", "10:31:08"), 3));
        assert!(!renamed(&page, &with(&page, 0, "Inbox (4)", ""), 3));
        assert!(!renamed(&page, &with(&page, 1, "Inbox (4)", ""), 3));
        assert!(!renamed(&page, &with(&page, 5, "Note", "ab"), 7));
        assert!(!renamed(&page, &with(&page, 6, "Upload", "11"), 7));
    }

    /// P2.2.9: a text too long for a `value` is in runs, and names what the
    /// `value` would have: nothing in a text field, its row anywhere else.
    #[test]
    fn a_long_text_names_what_a_short_one_does() {
        let form: Spec = vec![
            (0, ListItem, "", ""),
            (1, TextInput, "Note", ""),
            (2, TextRun, "", "one"),
            (2, TextRun, "", "two"),
            (1, Button, "Save", ""),
        ];
        assert!(!renamed(&form, &with(&form, 3, "", "three"), 4), "typed");
        let mut row = form.clone();
        row[1] = (1, Paragraph, "", "");
        assert!(renamed(&row, &with(&row, 3, "", "three"), 4), "the row's");
    }

    #[test]
    fn a_long_text_makes_no_container_of_its_node() {
        // Two long paragraphs side by side are no list of alike containers...
        let long: &str = "x".repeat(4096).leak();
        let page: Spec = vec![
            (0, Section, "", ""),
            (1, Paragraph, "", ""),
            (2, TextRun, "", long),
            (2, TextRun, "", "one"),
            (1, Paragraph, "", ""),
            (2, TextRun, "", long),
            (2, TextRun, "", "two"),
        ];
        assert!(!renamed(&page, &with(&page, 3, "", "three"), 1));
        // ...and a list whose rows' texts differ in length is still one.
        let list: Spec = vec![
            (0, Window, "w", ""),
            (1, Group, "", ""),
            (2, TextRun, "", long),
            (2, TextRun, "", "one"),
            (2, TextRun, "", "more"),
            (2, Button, "Delete", ""),
            (1, Group, "", ""),
            (2, TextRun, "", long),
            (2, TextRun, "", "two"),
            (2, Button, "Delete", ""),
        ];
        assert!(renamed(&list, &with(&list, 8, "", "three"), 9));
    }

    #[test]
    fn a_row_that_is_one_plain_text_run_is_a_row() {
        let list: Spec = vec![
            (0, List, "", ""),
            (1, Group, "", ""),
            (2, TextRun, "", "Alice"),
            (1, Group, "", ""),
            (2, TextRun, "", "Carol"),
        ];
        assert!(renamed(&list, &with(&list, 2, "", "Bob"), 1));
        assert!(!renamed(&list, &with(&list, 2, "", "Bob"), 3));
    }

    #[test]
    fn an_unnamed_wrapper_renames_nothing() {
        let bare: Spec = vec![
            (0, ListItem, "", ""),
            (1, TextRun, "", "Row 5"),
            (1, Button, "Delete", ""),
        ];
        let wrapped: Spec = vec![
            (0, ListItem, "", ""),
            (1, TextRun, "", "Row 5"),
            (1, Button, "Delete", ""),
            (1, GenericContainer, "", ""),
        ];
        assert!(!renamed(&bare, &wrapped, 2));
    }
}
