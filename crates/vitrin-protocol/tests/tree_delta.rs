// SPDX-License-Identifier: Apache-2.0
//! The delta format of `docs/protocol/12-semantic-nodes.md` (P2.2.2).
//!
//! Three things are held here:
//!
//! 1. **apply(diff(old, new), old) == new**, over 10 000 fuzzed tree pairs.
//!    The pairs are built by mutating a random tree with every structural
//!    event the format exists for (subtree insert and remove, reparent,
//!    reorder, a whole-tree reparent under a new root, a root replaced by
//!    one of its children, an SPA-style re-render of a subtree) and every
//!    per-node change (role, bounds, states, properties, including a
//!    property id no reader knows). The delta also survives its own
//!    encoding byte for byte.
//! 2. **Pathological pairs are rejected, never mis-applied**: a
//!    hand-built adversarial set, each case asserting the exact rule that
//!    refuses it. A whole-tree reparent is not pathological, and is asserted
//!    to apply correctly instead.
//! 3. **The page's worked examples**, byte for byte.
//!
//! A fourth, cheaper property: no byte string makes the reader panic, and
//! a corrupted delta that still decodes and applies yields a valid tree.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};
use vitrin_protocol::tree::{
    delta_is_worth_sending, diff, Bounds, Delta, Node, Op, Patch, Tree, TreeError,
    MAX_SOURCE_KEY_BYTES,
};

// --- a small deterministic generator --------------------------------------------

/// SplitMix64: proptest picks the seed (and reports it on failure); this
/// turns it into a tree pair. Structural generation through proptest's own
/// combinators would shrink better and read far worse.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    fn coin(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// A property id no reader knows: kept as opaque bytes end to end.
const UNKNOWN_PROPERTY: u32 = 0x9000;

fn random_node(rng: &mut Rng) -> Node {
    let role = NodeRole::ALL[rng.below(NodeRole::ALL.len())].to_wire();
    let bounds = rng.coin(70).then(|| Bounds {
        x: rng.below(2000) as i32 - 500,
        y: rng.below(2000) as i32 - 500,
        width: rng.below(1000) as u32,
        height: rng.below(1000) as u32,
    });
    let states: BTreeSet<u32> = (0..rng.below(4))
        .map(|_| NodeState::ALL[rng.below(NodeState::ALL.len())].to_wire())
        .collect();
    let mut properties = BTreeMap::new();
    for (id, percent) in [
        (NodeProperty::Name.to_wire(), 70),
        (NodeProperty::Description.to_wire(), 20),
        (NodeProperty::Value.to_wire(), 30),
        (NodeProperty::Confidence.to_wire(), 5),
        (UNKNOWN_PROPERTY, 5),
    ] {
        if rng.coin(percent) {
            properties.insert(id, random_value(rng, id));
        }
    }
    Node {
        role,
        bounds,
        states: states.into_iter().collect(),
        children: Vec::new(),
        properties,
    }
}

fn random_value(rng: &mut Rng, property: u32) -> Vec<u8> {
    if property == NodeProperty::Confidence.to_wire() {
        return vec![rng.below(256) as u8];
    }
    if property == UNKNOWN_PROPERTY {
        return (0..rng.below(6)).map(|_| rng.below(256) as u8).collect();
    }
    const WORDS: [&str; 8] = ["OK", "Cancel", "Name", "Ş", "card", "", "Done", "Ünal"];
    WORDS[rng.below(WORDS.len())].as_bytes().to_vec()
}

/// A builder that hands out ids which no tree of this pair has ever used,
/// the way the core's identity never reissues one within a session.
struct Ids(u32);

impl Ids {
    fn fresh(&mut self) -> u32 {
        self.0 += 1 + (self.0 % 3);
        self.0
    }
}

fn random_tree(rng: &mut Rng, ids: &mut Ids, max: usize) -> Tree {
    let count = rng.below(max + 1);
    let mut tree = Tree::empty();
    if count == 0 {
        return tree;
    }
    let mut order = Vec::with_capacity(count);
    for _ in 0..count {
        let id = ids.fresh();
        tree.nodes.insert(id, random_node(rng));
        if order.is_empty() {
            tree.root = id;
        } else {
            let parent = order[rng.below(order.len())];
            let list = &mut tree.nodes.get_mut(&parent).unwrap().children;
            let at = rng.below(list.len() + 1);
            list.insert(at, id);
        }
        order.push(id);
    }
    tree
}

fn parent_of(tree: &Tree, id: u32) -> Option<u32> {
    tree.nodes
        .iter()
        .find(|(_, n)| n.children.contains(&id))
        .map(|(&p, _)| p)
}

fn subtree(tree: &Tree, id: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        out.push(n);
        stack.extend_from_slice(&tree.nodes[&n].children);
    }
    out
}

fn detach(tree: &mut Tree, id: u32) {
    if let Some(p) = parent_of(tree, id) {
        tree.nodes
            .get_mut(&p)
            .unwrap()
            .children
            .retain(|&c| c != id);
    }
}

fn pick(rng: &mut Rng, tree: &Tree) -> Option<u32> {
    let ids: Vec<u32> = tree.nodes.keys().copied().collect();
    (!ids.is_empty()).then(|| ids[rng.below(ids.len())])
}

fn pick_non_root(rng: &mut Rng, tree: &Tree) -> Option<u32> {
    let ids: Vec<u32> = tree
        .nodes
        .keys()
        .copied()
        .filter(|&i| i != tree.root)
        .collect();
    (!ids.is_empty()).then(|| ids[rng.below(ids.len())])
}

/// Graft `sub` (a tree with fresh ids) under `parent` at a random position.
fn graft(rng: &mut Rng, tree: &mut Tree, parent: u32, sub: Tree) {
    if sub.nodes.is_empty() {
        return;
    }
    let root = sub.root;
    tree.nodes.extend(sub.nodes);
    let list = &mut tree.nodes.get_mut(&parent).unwrap().children;
    let at = rng.below(list.len() + 1);
    list.insert(at, root);
}

/// One random mutation, of every kind the format has to express.
fn mutate(rng: &mut Rng, ids: &mut Ids, tree: &mut Tree) {
    match rng.below(11) {
        // Per-node changes.
        0 => {
            if let Some(id) = pick(rng, tree) {
                tree.nodes.get_mut(&id).unwrap().role =
                    NodeRole::ALL[rng.below(NodeRole::ALL.len())].to_wire();
            }
        }
        1 => {
            if let Some(id) = pick(rng, tree) {
                let fresh = random_node(rng);
                tree.nodes.get_mut(&id).unwrap().bounds = fresh.bounds;
            }
        }
        2 => {
            if let Some(id) = pick(rng, tree) {
                let fresh = random_node(rng);
                tree.nodes.get_mut(&id).unwrap().states = fresh.states;
            }
        }
        3 => {
            if let Some(id) = pick(rng, tree) {
                let node = tree.nodes.get_mut(&id).unwrap();
                let property = [1, 2, 3, 0x8000, UNKNOWN_PROPERTY][rng.below(5)];
                if rng.coin(30) {
                    node.properties.remove(&property);
                } else {
                    node.properties
                        .insert(property, random_value(rng, property));
                }
            }
        }
        // Insert a subtree.
        4 => match pick(rng, tree) {
            Some(parent) => {
                let sub = random_tree(rng, ids, 6);
                graft(rng, tree, parent, sub);
            }
            None => *tree = random_tree(rng, ids, 8),
        },
        // Remove a subtree.
        5 => {
            if let Some(id) = pick_non_root(rng, tree) {
                detach(tree, id);
                for gone in subtree(tree, id) {
                    tree.nodes.remove(&gone);
                }
            }
        }
        // Reparent a subtree (to a node outside it).
        6 => {
            if let Some(id) = pick_non_root(rng, tree) {
                let inside: BTreeSet<u32> = subtree(tree, id).into_iter().collect();
                let targets: Vec<u32> = tree
                    .nodes
                    .keys()
                    .copied()
                    .filter(|t| !inside.contains(t))
                    .collect();
                let target = targets[rng.below(targets.len())];
                detach(tree, id);
                let list = &mut tree.nodes.get_mut(&target).unwrap().children;
                let at = rng.below(list.len() + 1);
                list.insert(at, id);
            }
        }
        // Reorder a child list.
        7 => {
            if let Some(id) = pick(rng, tree) {
                let list = &mut tree.nodes.get_mut(&id).unwrap().children;
                for i in (1..list.len()).rev() {
                    let j = rng.below(i + 1);
                    list.swap(i, j);
                }
            }
        }
        // A whole-tree reparent: a new root, the old one under it.
        8 => {
            if !tree.nodes.is_empty() {
                let id = ids.fresh();
                let mut node = random_node(rng);
                node.children.push(tree.root);
                if rng.coin(50) {
                    let extra = random_tree(rng, ids, 3);
                    if !extra.nodes.is_empty() {
                        node.children.insert(0, extra.root);
                        tree.nodes.extend(extra.nodes);
                    }
                }
                tree.nodes.insert(id, node);
                tree.root = id;
            }
        }
        // The root replaced by one of its children; its other children's
        // subtrees either move under the new root or go.
        9 => {
            let old_root = tree.root;
            let children = tree
                .nodes
                .get(&old_root)
                .map(|n| n.children.clone())
                .unwrap_or_default();
            if !children.is_empty() {
                let heir = children[rng.below(children.len())];
                let keep = rng.coin(50);
                for c in children.into_iter().filter(|&c| c != heir) {
                    if keep {
                        tree.nodes.get_mut(&heir).unwrap().children.push(c);
                    } else {
                        for gone in subtree(tree, c) {
                            tree.nodes.remove(&gone);
                        }
                    }
                }
                tree.nodes.remove(&old_root);
                tree.root = heir;
            }
        }
        // An SPA re-render: a subtree replaced by a fresh one in its place.
        _ => {
            if let Some(id) = pick_non_root(rng, tree) {
                let parent = parent_of(tree, id).unwrap();
                let at = tree.nodes[&parent]
                    .children
                    .iter()
                    .position(|&c| c == id)
                    .unwrap();
                for gone in subtree(tree, id) {
                    tree.nodes.remove(&gone);
                }
                let sub = random_tree(rng, ids, 12);
                let list = &mut tree.nodes.get_mut(&parent).unwrap().children;
                list.remove(at);
                if !sub.nodes.is_empty() {
                    list.insert(at, sub.root);
                    tree.nodes.extend(sub.nodes);
                }
            } else if rng.coin(30) {
                *tree = Tree::empty();
            }
        }
    }
}

fn pair(seed: u64) -> (Tree, Tree) {
    let mut rng = Rng(seed);
    let mut ids = Ids(0);
    let old = random_tree(&mut rng, &mut ids, 40);
    let mut new = old.clone();
    for _ in 0..rng.below(9) {
        mutate(&mut rng, &mut ids, &mut new);
    }
    (old, new)
}

// --- 1. the property ---------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 10_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn apply_of_diff_is_the_new_tree(seed in any::<u64>(), base_version in 1u32..1_000_000) {
        let (old, new) = pair(seed);
        prop_assert_eq!(old.validate(), Ok(()));
        prop_assert_eq!(new.validate(), Ok(()), "the generator built an invalid tree");
        // Full trees round-trip, canonically.
        prop_assert_eq!(Tree::decode(&new.encode()), Ok(new.clone()));

        let version = if old == new && seed % 2 == 0 { base_version } else { base_version + 1 };
        let delta = diff(&old, &new, base_version, version);
        prop_assert_eq!(old == new, delta.ops.is_empty());

        let bytes = delta.encode();
        let decoded = Delta::decode(&bytes);
        prop_assert_eq!(decoded.as_ref(), Ok(&delta));
        prop_assert_eq!(decoded.unwrap().encode(), bytes.clone(), "delta encoding is not canonical");

        let applied = Delta::decode(&bytes).unwrap().apply(&old, base_version);
        prop_assert_eq!(applied.as_ref(), Ok(&new));
        prop_assert_eq!(applied.unwrap().encode(), new.encode());

        // The base is bound: the same delta against any other held version
        // is refused before anything is read.
        prop_assert_eq!(
            delta.apply(&old, base_version + 7),
            Err(TreeError::BaseVersion { held: base_version + 7, base: base_version })
        );
    }

    /// No byte string panics the reader; a corrupted delta that still
    /// decodes and applies yields a tree that passes every rule.
    #[test]
    fn a_corrupted_delta_is_rejected_or_valid(seed in any::<u64>(), at in any::<usize>(), byte in any::<u8>()) {
        let (old, new) = pair(seed);
        let delta = diff(&old, &new, 5, 6);
        let mut bytes = delta.encode();
        let at = at % bytes.len();
        bytes[at] = byte;
        if let Ok(d) = Delta::decode(&bytes) {
            if let Ok(tree) = d.apply(&old, 5) {
                prop_assert_eq!(tree.validate(), Ok(()));
            }
        }
        // Every proper prefix is truncated, and says so.
        let cut = at % delta.encode().len();
        prop_assert!(Delta::decode(&delta.encode()[..cut]).is_err());
    }
}

/// The 10 000 cases are only as good as the pairs: this pins that the
/// generator actually produces every op kind and every structural event,
/// so a generator that drifted into producing trivial pairs fails here
/// rather than passing the property vacuously.
#[test]
fn the_generator_covers_every_event() {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for seed in 0..2_000u64 {
        let (old, new) = pair(seed);
        let delta = diff(&old, &new, 1, 2);
        let mut note = |what| *seen.entry(what).or_default() += 1;
        for op in &delta.ops {
            note(match op {
                Op::Splice { .. } => "splice",
                Op::Remove { .. } => "remove",
                Op::Insert { .. } => "insert",
                Op::Patch { .. } => "patch",
            });
        }
        if delta.ops.is_empty() {
            note("unchanged");
        }
        if old.root != new.root && old.root != 0 && new.root != 0 {
            note("new root");
            if new.nodes.contains_key(&old.root) {
                note("old root kept below the new one");
            }
        }
        if old.nodes.is_empty() != new.nodes.is_empty() {
            note("to or from the empty tree");
        }
        let moved = old.nodes.keys().any(|id| {
            new.nodes.contains_key(id)
                && old
                    .nodes
                    .iter()
                    .find(|(_, n)| n.children.contains(id))
                    .map(|(p, _)| p)
                    != new
                        .nodes
                        .iter()
                        .find(|(_, n)| n.children.contains(id))
                        .map(|(p, _)| p)
        });
        if moved {
            note("reparent");
        }
        if delta.ops.len() >= 10 {
            note("ten or more ops");
        }
    }
    for event in [
        "splice",
        "remove",
        "insert",
        "patch",
        "unchanged",
        "new root",
        "old root kept below the new one",
        "to or from the empty tree",
        "reparent",
        "ten or more ops",
    ] {
        let n = seen.get(event).copied().unwrap_or(0);
        assert!(
            n >= 20,
            "the generator produced {event:?} only {n} times: {seen:?}"
        );
    }
}

// --- 2. the adversarial set ----------------------------------------------------------

fn node(role: NodeRole, children: &[u32]) -> Node {
    Node {
        role: role.to_wire(),
        children: children.to_vec(),
        ..Node::default()
    }
}

/// 1 (window) → [2 (group) → [3 (button)], 4 (button)]
fn base() -> Tree {
    let mut tree = Tree {
        root: 1,
        nodes: BTreeMap::new(),
    };
    tree.nodes.insert(1, node(NodeRole::Window, &[2, 4]));
    tree.nodes.insert(2, node(NodeRole::Group, &[3]));
    tree.nodes.insert(3, node(NodeRole::Button, &[]));
    tree.nodes.insert(4, node(NodeRole::Button, &[]));
    tree.validate().unwrap();
    tree
}

fn delta(root: u32, ops: Vec<Op>) -> Delta {
    Delta {
        base_version: 10,
        version: 11,
        root,
        ops,
    }
}

fn splice(parent: u32, index: u32, delete: u32, insert: &[u32]) -> Op {
    Op::Splice {
        parent,
        index,
        delete,
        insert: insert.to_vec(),
    }
}

/// Every case goes through the bytes too, so a rule enforced only on the
/// in-memory path cannot pass for one enforced on the wire.
fn apply(d: &Delta) -> Result<Tree, TreeError> {
    let via_memory = d.apply(&base(), 10);
    let via_bytes = Delta::decode(&d.encode()).and_then(|d| d.apply(&base(), 10));
    assert_eq!(
        via_memory, via_bytes,
        "the in-memory and wire paths disagree"
    );
    via_memory
}

#[test]
fn a_whole_tree_reparent_applies_exactly() {
    // A new root 9 over the old root 1: legitimate, and expressed by one
    // insert and a new root, with the old tree moving at zero cost.
    let mut new = base();
    new.nodes.insert(9, node(NodeRole::Pane, &[1]));
    new.root = 9;
    let d = diff(&base(), &new, 10, 11);
    assert_eq!(
        d.ops,
        vec![Op::Insert {
            id: 9,
            node: node(NodeRole::Pane, &[1])
        }]
    );
    assert_eq!(apply(&d), Ok(new));
}

#[test]
fn a_whole_tree_reparent_without_moving_the_root_is_rejected() {
    // The new node claims the old root as its child, but the header still
    // names the old root: a root that is a child.
    let d = delta(
        1,
        vec![Op::Insert {
            id: 9,
            node: node(NodeRole::Pane, &[1]),
        }],
    );
    assert_eq!(apply(&d), Err(TreeError::Root { root: 1 }));
}

#[test]
fn an_id_reuse_attempt_is_rejected() {
    // Node 4 removed and a new node handed its id in the same delta: the
    // exact move that would re-bind a held reference to node 4 silently.
    let mut reused = node(NodeRole::PasswordInput, &[]);
    reused.properties.insert(1, b"card number".to_vec());
    let d = delta(
        1,
        vec![
            splice(1, 1, 1, &[4]),
            Op::Remove { id: 4 },
            Op::Insert {
                id: 4,
                node: reused.clone(),
            },
        ],
    );
    // The splice keeps 4 attached, so its removal is refused first...
    assert_eq!(apply(&d), Err(TreeError::BadRemove { id: 4 }));
    // ...and with 4 properly detached, the insert of its id is.
    let d = delta(
        1,
        vec![
            splice(1, 1, 1, &[]),
            Op::Remove { id: 4 },
            Op::Insert {
                id: 4,
                node: reused.clone(),
            },
        ],
    );
    assert_eq!(apply(&d), Err(TreeError::IdReuse { id: 4 }));
    // An insert over a node that is still there is the same reuse.
    let d = delta(
        1,
        vec![Op::Insert {
            id: 3,
            node: reused,
        }],
    );
    assert_eq!(apply(&d), Err(TreeError::IdReuse { id: 3 }));
}

#[test]
fn a_cycle_attempt_is_rejected() {
    // 2 detached from 1 and put under its own child 3: a loop cut off from
    // the root.
    let d = delta(1, vec![splice(1, 0, 1, &[]), splice(3, 0, 0, &[2])]);
    assert_eq!(apply(&d), Err(TreeError::Unreachable { id: 2 }));
    // A node listing itself.
    let d = delta(1, vec![splice(1, 0, 1, &[]), splice(2, 1, 0, &[2])]);
    assert_eq!(apply(&d), Err(TreeError::Unreachable { id: 2 }));
    // The root put under a descendant.
    let d = delta(1, vec![splice(3, 0, 0, &[1])]);
    assert_eq!(apply(&d), Err(TreeError::Root { root: 1 }));
}

#[test]
fn a_reparent_must_detach_and_attach() {
    // 3 attached under 4 without leaving 2: two parents.
    let d = delta(1, vec![splice(4, 0, 0, &[3])]);
    assert_eq!(apply(&d), Err(TreeError::Parentage { id: 3 }));
    // 3 detached and attached nowhere: an orphan.
    let d = delta(1, vec![splice(2, 0, 1, &[])]);
    assert_eq!(apply(&d), Err(TreeError::Parentage { id: 3 }));
    // Done properly, it applies.
    let d = delta(1, vec![splice(2, 0, 1, &[]), splice(4, 0, 0, &[3])]);
    let tree = apply(&d).unwrap();
    assert_eq!(tree.nodes[&4].children, vec![3]);
    assert!(tree.nodes[&2].children.is_empty());
}

#[test]
fn removes_name_detached_nodes_only() {
    // Still attached.
    let d = delta(1, vec![Op::Remove { id: 2 }]);
    assert_eq!(apply(&d), Err(TreeError::BadRemove { id: 2 }));
    // A descendant of a removed node is already gone.
    let d = delta(
        1,
        vec![
            splice(1, 0, 1, &[]),
            Op::Remove { id: 2 },
            Op::Remove { id: 3 },
        ],
    );
    assert_eq!(apply(&d), Err(TreeError::BadRemove { id: 3 }));
    // Not a node at all.
    let d = delta(1, vec![Op::Remove { id: 77 }]);
    assert_eq!(apply(&d), Err(TreeError::BadRemove { id: 77 }));
    // A subtree removal takes the whole subtree, and nothing else.
    let d = delta(1, vec![splice(1, 0, 1, &[]), Op::Remove { id: 2 }]);
    let tree = apply(&d).unwrap();
    assert_eq!(tree.nodes.keys().copied().collect::<Vec<_>>(), vec![1, 4]);
    // A node moved out of a removed subtree first survives it: detached
    // from its old parent and attached to its new one, both by splice.
    let d = delta(
        1,
        vec![
            splice(1, 0, 1, &[3]),
            splice(2, 0, 1, &[]),
            Op::Remove { id: 2 },
        ],
    );
    let tree = apply(&d).unwrap();
    assert_eq!(tree.nodes[&1].children, vec![3, 4]);
    assert_eq!(diff(&base(), &tree, 10, 11), d);
    // Attached to the new parent but never detached from the old: the
    // removal takes it, and the new parent is left naming nothing.
    let d = delta(1, vec![splice(1, 0, 1, &[3]), Op::Remove { id: 2 }]);
    assert_eq!(
        apply(&d),
        Err(TreeError::DanglingChild {
            parent: 1,
            child: 3
        })
    );
    // Removing the root empties the tree only with root 0 in the header.
    assert_eq!(
        apply(&delta(0, vec![Op::Remove { id: 1 }])),
        Ok(Tree::empty())
    );
    assert_eq!(
        apply(&delta(1, vec![Op::Remove { id: 1 }])),
        Err(TreeError::Root { root: 1 })
    );
}

#[test]
fn splices_are_bounded_and_change_something() {
    assert_eq!(
        apply(&delta(1, vec![splice(1, 2, 1, &[])])),
        Err(TreeError::BadSplice { parent: 1 })
    );
    assert_eq!(
        apply(&delta(1, vec![splice(1, 0, u32::MAX, &[])])),
        Err(TreeError::BadSplice { parent: 1 })
    );
    assert_eq!(
        apply(&delta(1, vec![splice(1, 0, 0, &[])])),
        Err(TreeError::BadSplice { parent: 1 })
    );
    assert_eq!(
        apply(&delta(1, vec![splice(1, 0, 0, &[0])])),
        Err(TreeError::BadSplice { parent: 1 })
    );
    // On a node the base tree does not have: an inserted node carries its
    // own child list.
    let d = delta(
        1,
        vec![
            splice(1, 2, 0, &[9]),
            splice(9, 0, 0, &[3]),
            Op::Insert {
                id: 9,
                node: node(NodeRole::Group, &[]),
            },
        ],
    );
    assert_eq!(apply(&d), Err(TreeError::BadSplice { parent: 9 }));
}

#[test]
fn patches_change_present_base_nodes_only() {
    let set = |v: &[u8]| Patch {
        set: BTreeMap::from([(1, v.to_vec())]),
        ..Patch::default()
    };
    // A patch on a node this delta inserted: the insert already carried it.
    let d = delta(
        1,
        vec![
            splice(1, 2, 0, &[9]),
            Op::Insert {
                id: 9,
                node: node(NodeRole::Button, &[]),
            },
            Op::Patch {
                id: 9,
                patch: set(b"x"),
            },
        ],
    );
    assert_eq!(apply(&d), Err(TreeError::BadPatch { id: 9 }));
    // On a removed node.
    let d = delta(
        1,
        vec![
            splice(1, 1, 1, &[]),
            Op::Remove { id: 4 },
            Op::Patch {
                id: 4,
                patch: set(b"x"),
            },
        ],
    );
    assert_eq!(apply(&d), Err(TreeError::BadPatch { id: 4 }));
    // Empty.
    let d = delta(
        1,
        vec![Op::Patch {
            id: 3,
            patch: Patch::default(),
        }],
    );
    assert_eq!(apply(&d), Err(TreeError::BadPatch { id: 3 }));
    // Unsetting a property the node does not have: the base is not the
    // one the delta was computed against.
    let unset = Patch {
        unset: BTreeSet::from([2]),
        ..Patch::default()
    };
    let d = delta(
        1,
        vec![Op::Patch {
            id: 3,
            patch: unset,
        }],
    );
    assert_eq!(apply(&d), Err(TreeError::BadPatch { id: 3 }));
    // Setting and unsetting one property.
    let both = Patch {
        set: BTreeMap::from([(1, b"x".to_vec())]),
        unset: BTreeSet::from([1]),
        ..Patch::default()
    };
    let d = delta(1, vec![Op::Patch { id: 3, patch: both }]);
    assert_eq!(apply(&d), Err(TreeError::BadPatch { id: 3 }));
    // A value a known property may not hold.
    let d = delta(
        1,
        vec![Op::Patch {
            id: 3,
            patch: set(b"nul\0"),
        }],
    );
    assert_eq!(apply(&d), Err(TreeError::BadProperties { id: 3 }));
    // A source key is opaque bytes, NUL included, 1 to 255 of them.
    let key = |v: Vec<u8>| Patch {
        set: BTreeMap::from([(NodeProperty::SourceKey.to_wire(), v)]),
        ..Patch::default()
    };
    for ok in [
        vec![0],
        vec![0xff; MAX_SOURCE_KEY_BYTES],
        b":1.2\0/a/7".to_vec(),
    ] {
        let d = delta(
            1,
            vec![Op::Patch {
                id: 3,
                patch: key(ok),
            }],
        );
        assert!(apply(&d).is_ok());
    }
    for bad in [vec![], vec![b'k'; MAX_SOURCE_KEY_BYTES + 1]] {
        let d = delta(
            1,
            vec![Op::Patch {
                id: 3,
                patch: key(bad),
            }],
        );
        assert_eq!(apply(&d), Err(TreeError::BadProperties { id: 3 }));
    }
    // What says how many rows a list has is a u32, and a node that leaves
    // no child out says nothing.
    for property in [
        NodeProperty::PositionInSet,
        NodeProperty::SizeOfSet,
        NodeProperty::RowCount,
        NodeProperty::ChildrenOmitted,
    ] {
        let count = |v: Vec<u8>| {
            let patch = Patch {
                set: BTreeMap::from([(property.to_wire(), v)]),
                ..Patch::default()
            };
            apply(&delta(1, vec![Op::Patch { id: 3, patch }]))
        };
        let refused = Err(TreeError::BadProperties { id: 3 });
        assert!(count(500u32.to_le_bytes().to_vec()).is_ok());
        for bad in [vec![], vec![1], vec![1; 3], vec![1; 5], vec![1; 8]] {
            assert_eq!(count(bad), refused, "{property:?}");
        }
        if property == NodeProperty::ChildrenOmitted {
            assert_eq!(count(vec![0; 4]), refused);
        } else {
            assert!(count(vec![0; 4]).is_ok(), "{property:?} may be 0");
        }
    }
    // A role that is not a node_role entry.
    let role = Patch {
        role: Some(0x7fff),
        ..Patch::default()
    };
    let d = delta(1, vec![Op::Patch { id: 3, patch: role }]);
    assert_eq!(
        apply(&d),
        Err(TreeError::BadRole {
            id: 3,
            role: 0x7fff
        })
    );
}

#[test]
fn versions_bind_the_delta_to_its_base() {
    let ok = delta(1, vec![]);
    assert_eq!(
        ok.apply(&base(), 9),
        Err(TreeError::BaseVersion { held: 9, base: 10 })
    );
    for (base_version, version, ops) in [
        (0, 1, vec![]),
        (10, 9, vec![]),
        (
            10,
            10,
            vec![Op::Patch {
                id: 3,
                patch: Patch {
                    role: Some(18),
                    ..Patch::default()
                },
            }],
        ),
    ] {
        let d = Delta {
            base_version,
            version,
            root: 1,
            ops,
        };
        assert_eq!(d.apply(&base(), base_version), Err(TreeError::VersionOrder));
        assert_eq!(Delta::decode(&d.encode()), Err(TreeError::VersionOrder));
    }
    // Same version, no ops: the empty delta, "nothing changed".
    let same = Delta {
        base_version: 10,
        version: 10,
        root: 1,
        ops: vec![],
    };
    assert_eq!(same.apply(&base(), 10), Ok(base()));
    // An empty delta still names the root, and must name the right one.
    let wrong_root = Delta {
        base_version: 10,
        version: 12,
        root: 3,
        ops: vec![],
    };
    assert_eq!(
        wrong_root.apply(&base(), 10),
        Err(TreeError::Root { root: 3 })
    );
}

#[test]
fn ops_must_be_in_canonical_order_and_known() {
    // Patch before remove.
    let d = delta(
        1,
        vec![
            Op::Patch {
                id: 3,
                patch: Patch {
                    role: Some(18),
                    ..Patch::default()
                },
            },
            Op::Remove { id: 4 },
        ],
    );
    assert_eq!(apply_err_only(&d), TreeError::OpOrder);
    // Two splices on one parent.
    let d = delta(1, vec![splice(1, 0, 1, &[]), splice(1, 0, 1, &[])]);
    assert_eq!(apply_err_only(&d), TreeError::OpOrder);
    // Keys descending within a kind.
    let d = delta(1, vec![splice(2, 0, 1, &[]), splice(1, 0, 1, &[3])]);
    assert_eq!(apply_err_only(&d), TreeError::OpOrder);

    // An op kind the format does not define is never skipped.
    let mut bytes = delta(1, vec![Op::Remove { id: 4 }]).encode();
    bytes[28..32].copy_from_slice(&9u32.to_le_bytes());
    assert_eq!(Delta::decode(&bytes), Err(TreeError::UnknownOp(9)));
    // op_len disagreeing with the op's own fields.
    let mut bytes = delta(1, vec![Op::Remove { id: 4 }]).encode();
    bytes[24..28].copy_from_slice(&12u32.to_le_bytes());
    assert!(Delta::decode(&bytes).is_err());
    // Trailing bytes; a full tree handed to the delta reader; the reverse.
    let mut bytes = delta(1, vec![]).encode();
    bytes.push(0);
    assert_eq!(Delta::decode(&bytes), Err(TreeError::TrailingBytes));
    assert_eq!(Delta::decode(&base().encode()), Err(TreeError::BadMagic));
    assert_eq!(
        Tree::decode(&delta(1, vec![]).encode()),
        Err(TreeError::BadMagic)
    );
}

fn apply_err_only(d: &Delta) -> TreeError {
    let err = d.apply(&base(), 10).unwrap_err();
    assert_eq!(Delta::decode(&d.encode()), Err(err.clone()));
    err
}

#[test]
fn the_size_trigger_never_refuses_the_empty_delta() {
    // The empty tree is 16 bytes and the empty delta 24: "nothing changed"
    // is still answered as a delta.
    assert!(delta_is_worth_sending(24, 16, 0));
    assert!(!delta_is_worth_sending(16, 16, 1));
    assert!(delta_is_worth_sending(15, 16, 1));
}

// --- 3. the page's worked examples ----------------------------------------------------

#[test]
fn golden_the_pages_delta_examples() {
    // The page's one-button tree at version 3.
    let ok = [
        0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, // header
        50, 0, 0, 0, // record_len
        1, 0, 0, 0, 18, 0, 0, 0, 1, 0, 0, 0, // id 1, button, has bounds
        10, 0, 0, 0, 20, 0, 0, 0, 80, 0, 0, 0, 30, 0, 0, 0, // bounds
        0, 0, 0, 0, 0, 0, 0, 0, // no states, no children
        1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, b'O', b'K', // name "OK"
    ];
    let old = Tree::decode(&ok).unwrap();

    // Nothing changed between version 3 and version 5 (24 bytes).
    let empty: [u8; 24] = [
        0x56, 0x54, 0x52, 0x44, 1, 0, 0, 0, // "VTRD", format 1
        3, 0, 0, 0, 5, 0, 0, 0, // base_version 3, version 5
        1, 0, 0, 0, 0, 0, 0, 0, // root 1, no ops
    ];
    let d = diff(&old, &old, 3, 5);
    assert_eq!(d.encode(), empty);
    assert_eq!(
        Delta::decode(&empty).unwrap().apply(&old, 3),
        Ok(old.clone())
    );

    // The button renamed "Done" at version 4 (60 bytes).
    let renamed: [u8; 60] = [
        0x56, 0x54, 0x52, 0x44, 1, 0, 0, 0, // "VTRD", format 1
        3, 0, 0, 0, 4, 0, 0, 0, // base_version 3, version 4
        1, 0, 0, 0, 1, 0, 0, 0, // root 1, 1 op
        32, 0, 0, 0, // op_len 32
        4, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, // patch, id 1, no fields
        1, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, b'D', b'o', b'n', b'e', // set name "Done"
        0, 0, 0, 0, // unset nothing
    ];
    let mut new = old.clone();
    new.nodes
        .get_mut(&1)
        .unwrap()
        .properties
        .insert(1, b"Done".to_vec());
    let d = diff(&old, &new, 3, 4);
    assert_eq!(d.encode(), renamed);
    assert_eq!(Delta::decode(&renamed).unwrap().apply(&old, 3), Ok(new));
}

/// The page's two-run text (P2.2.9), and what an edit of its first line costs:
/// a patch of that run's `value`, with nothing of the other run in it.
#[test]
fn golden_the_pages_two_run_text() {
    let text = ["a".repeat(4095) + "\n", "b".to_owned()];
    let mut bytes = vec![
        0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, // 3 nodes, root 1
        63, 0, 0, 0, // record_len
        1, 0, 0, 0, 31, 0, 0, 0, 0, 0, 0, 0, // id 1, multiline_text_input, no bounds
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
        0, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, // no states, children 2 and 3
        1, 0, 0, 0, 0x01, 0x80, 0, 0, 7, 0, 0, 0, // source_key, 7 bytes
        b':', b'1', b'.', b'2', 0, b'/', b'n',
    ];
    for (id, run) in [2u8, 3].into_iter().zip(&text) {
        bytes.extend(((57 + run.len() + 8) as u32).to_le_bytes()); // record_len
        bytes.extend([id, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]); // text_run, no bounds
        bytes.extend([0; 24]); // nor states, nor children
        bytes.extend([2, 0, 0, 0, 3, 0, 0, 0]); // 2 properties: value,
        bytes.extend((run.len() as u32).to_le_bytes());
        bytes.extend(run.as_bytes());
        bytes.extend([0x01, 0x80, 0, 0, 9, 0, 0, 0]); // and source_key, 9 bytes
        bytes.extend([b':', b'1', b'.', b'2', 0, b'/', b'n', 0, b'0' + id - 1]);
    }
    assert_eq!(bytes.len(), 4318);
    let old = Tree::decode(&bytes).unwrap();
    assert_eq!(old.encode(), bytes);
    let read: Vec<u8> = old.nodes[&1]
        .children
        .iter()
        .flat_map(|run| old.nodes[run].properties[&3].clone())
        .collect();
    assert_eq!(read, text.concat().into_bytes());

    let mut new = old.clone();
    let edited = b"A".to_vec();
    new.nodes
        .get_mut(&2)
        .unwrap()
        .properties
        .insert(3, edited.clone());
    let delta = diff(&old, &new, 3, 4);
    let patch = Patch {
        set: BTreeMap::from([(3, edited)]),
        ..Patch::default()
    };
    assert_eq!(delta.ops, [Op::Patch { id: 2, patch }]);
}

// --- 4. the shared golden vectors (P2.2.5) ----------------------------------------------

/// The delta vectors every other implementation replays: the SDK's tree
/// cache (`sdk/python/tests/test_tree_cache.py`) holds itself to them, so a
/// reader written from the page and this one cannot drift apart without a
/// red build on one side.
const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sdk/python/tests/golden/tree_deltas.txt"
);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The vector file, built from this crate's writer and differ:
///
/// - `chain <n>` starts a chain; `full <version> <hex>` is its first tree;
///   then each step is `delta <hex>` (the reference differ's delta from the
///   previous tree) and `tree <version> <hex>` (the canonical encoding of the
///   tree it must produce). Steps cover every op kind and every patch field,
///   an unknown property id, a new root, the empty tree, and the empty delta.
/// - `base <version> <hex>` then `refuse <name> <hex>` lines: deltas against
///   the last base before them which a reader must reject whole, each one
///   refused by this crate's applier too. Each is one a reader that skipped
///   the rule it names could otherwise apply, where one exists.
fn golden_vectors() -> String {
    let mut out = String::from(
        "# SPDX-License-Identifier: Apache-2.0\n\
         # Golden semantic-tree delta vectors (P2.2.5). GENERATED by\n\
         # crates/vitrin-protocol/tests/tree_delta.rs from the reference writer and\n\
         # differ; do not edit. Regenerate with:\n\
         #   cargo xtask bless --filter golden_delta_vectors\n\
         # Format: docs/protocol/12-semantic-nodes.md. Lines: chain N | full V HEX |\n\
         # delta HEX | tree V HEX | base V HEX | refuse NAME HEX.\n",
    );
    let (mut kinds, mut fields) = (BTreeSet::new(), BTreeSet::new());
    let (mut new_root, mut to_empty, mut from_empty, mut empty_delta) = (0, 0, 0, 0);
    for chain in 1..=6u64 {
        let mut rng = Rng(chain.wrapping_mul(0x5851_f42d_4c95_7f2d));
        let mut ids = Ids(0);
        let mut tree = random_tree(&mut rng, &mut ids, 16);
        let mut version = 1 + rng.below(5) as u32;
        out += &format!("chain {chain}\nfull {version} {}\n", hex(&tree.encode()));
        for step in 0..12 {
            let mut next = tree.clone();
            // Every fifth step changes nothing: the empty delta, at a later
            // version (a frame or a layout move re-stamped the tree).
            if step % 5 != 4 {
                for _ in 0..1 + rng.below(4) {
                    mutate(&mut rng, &mut ids, &mut next);
                }
            }
            // The first chain passes through the empty tree and out of it,
            // so both directions are in the corpus whatever the generator
            // happens to draw.
            if chain == 1 && step == 6 {
                next = Tree::empty();
            }
            if chain == 1 && step == 7 {
                while next.root == 0 {
                    next = random_tree(&mut rng, &mut ids, 16);
                }
            }
            let next_version = version + 1 + rng.below(3) as u32;
            let d = diff(&tree, &next, version, next_version);
            let bytes = d.encode();
            assert_eq!(
                Delta::decode(&bytes).and_then(|d| d.apply(&tree, version)),
                Ok(next.clone()),
                "chain {chain} step {step}"
            );
            for op in &d.ops {
                kinds.insert(match op {
                    Op::Splice { .. } => "splice",
                    Op::Remove { .. } => "remove",
                    Op::Insert { node, .. } => {
                        if node.properties.contains_key(&UNKNOWN_PROPERTY) {
                            fields.insert("unknown");
                        }
                        "insert"
                    }
                    Op::Patch { patch, .. } => {
                        for (on, field) in [
                            (patch.role.is_some(), "role"),
                            (patch.bounds.is_some(), "bounds"),
                            (patch.states.is_some(), "states"),
                            (!patch.set.is_empty(), "set"),
                            (!patch.unset.is_empty(), "unset"),
                            (patch.set.contains_key(&UNKNOWN_PROPERTY), "unknown"),
                        ] {
                            if on {
                                fields.insert(field);
                            }
                        }
                        "patch"
                    }
                });
            }
            new_root += usize::from(tree.root != 0 && next.root != 0 && tree.root != next.root);
            to_empty += usize::from(tree.root != 0 && next.root == 0);
            from_empty += usize::from(tree.root == 0 && next.root != 0);
            empty_delta += usize::from(d.ops.is_empty());
            out += &format!(
                "delta {}\ntree {next_version} {}\n",
                hex(&bytes),
                hex(&next.encode())
            );
            tree = next;
            version = next_version;
        }
    }
    assert_eq!(
        kinds.len(),
        4,
        "the chains carry every op kind, not {kinds:?}"
    );
    assert_eq!(
        fields.len(),
        6,
        "the chains carry every patch field and an unknown property id, not {fields:?}"
    );
    assert!(
        new_root > 0 && to_empty > 0 && from_empty > 0 && empty_delta > 0,
        "new root {new_root}, to empty {to_empty}, from empty {from_empty}, \
         empty delta {empty_delta}"
    );

    // Refusals, against `base()` held at version 10: the adversarial set,
    // through the bytes.
    out += &format!("base 10 {}\n", hex(&base().encode()));
    let mut reused = node(NodeRole::PasswordInput, &[]);
    reused.properties.insert(1, b"card number".to_vec());
    let set = |v: &[u8]| Patch {
        set: BTreeMap::from([(1, v.to_vec())]),
        ..Patch::default()
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "id-reuse",
            delta(
                1,
                vec![
                    splice(1, 1, 1, &[]),
                    Op::Remove { id: 4 },
                    Op::Insert {
                        id: 4,
                        node: reused.clone(),
                    },
                ],
            )
            .encode(),
        ),
        // The reuses that would otherwise apply: the reissued id is
        // reachable, so only the id rule itself refuses them.
        (
            "id-reuse-under-new-node",
            delta(
                1,
                vec![
                    splice(1, 1, 1, &[9]),
                    Op::Remove { id: 4 },
                    Op::Insert {
                        id: 4,
                        node: reused.clone(),
                    },
                    Op::Insert {
                        id: 9,
                        node: node(NodeRole::Pane, &[4]),
                    },
                ],
            )
            .encode(),
        ),
        (
            "id-reuse-as-new-root",
            delta(
                4,
                vec![
                    Op::Remove { id: 1 },
                    Op::Insert {
                        id: 4,
                        node: reused.clone(),
                    },
                ],
            )
            .encode(),
        ),
        (
            "insert-over-present",
            delta(
                1,
                vec![Op::Insert {
                    id: 3,
                    node: reused,
                }],
            )
            .encode(),
        ),
        (
            "cycle",
            delta(1, vec![splice(1, 0, 1, &[]), splice(3, 0, 0, &[2])]).encode(),
        ),
        (
            "self-child",
            delta(1, vec![splice(1, 0, 1, &[]), splice(2, 1, 0, &[2])]).encode(),
        ),
        (
            "root-under-descendant",
            delta(1, vec![splice(3, 0, 0, &[1])]).encode(),
        ),
        (
            "attach-without-detach",
            delta(1, vec![splice(4, 0, 0, &[3])]).encode(),
        ),
        (
            "remove-attached",
            delta(1, vec![Op::Remove { id: 2 }]).encode(),
        ),
        (
            "remove-absent",
            delta(1, vec![Op::Remove { id: 77 }]).encode(),
        ),
        (
            "splice-past-end",
            delta(1, vec![splice(1, 2, 1, &[])]).encode(),
        ),
        (
            "splice-changes-nothing",
            delta(1, vec![splice(1, 0, 0, &[])]).encode(),
        ),
        (
            "patch-inserted",
            delta(
                1,
                vec![
                    splice(1, 2, 0, &[9]),
                    Op::Insert {
                        id: 9,
                        node: node(NodeRole::Button, &[]),
                    },
                    Op::Patch {
                        id: 9,
                        patch: set(b"x"),
                    },
                ],
            )
            .encode(),
        ),
        (
            "patch-empty",
            delta(
                1,
                vec![Op::Patch {
                    id: 3,
                    patch: Patch::default(),
                }],
            )
            .encode(),
        ),
        (
            "unset-absent",
            delta(
                1,
                vec![Op::Patch {
                    id: 3,
                    patch: Patch {
                        unset: BTreeSet::from([2]),
                        ..Patch::default()
                    },
                }],
            )
            .encode(),
        ),
        (
            "set-and-unset",
            delta(
                1,
                vec![Op::Patch {
                    id: 3,
                    patch: Patch {
                        set: BTreeMap::from([(1, b"x".to_vec())]),
                        unset: BTreeSet::from([1]),
                        ..Patch::default()
                    },
                }],
            )
            .encode(),
        ),
        (
            "nul-in-name",
            delta(
                1,
                vec![Op::Patch {
                    id: 3,
                    patch: set(b"nul\0"),
                }],
            )
            .encode(),
        ),
        (
            "op-order",
            delta(
                1,
                vec![
                    Op::Patch {
                        id: 3,
                        patch: Patch {
                            role: Some(18),
                            ..Patch::default()
                        },
                    },
                    Op::Remove { id: 4 },
                ],
            )
            .encode(),
        ),
        // Out of order but otherwise applicable, so only the order rule
        // refuses them.
        (
            "op-order-descending-keys",
            delta(
                1,
                vec![
                    Op::Patch {
                        id: 4,
                        patch: set(b"y"),
                    },
                    Op::Patch {
                        id: 3,
                        patch: set(b"x"),
                    },
                ],
            )
            .encode(),
        ),
        (
            "op-twice-on-one-node",
            delta(
                1,
                vec![
                    Op::Patch {
                        id: 3,
                        patch: set(b"x"),
                    },
                    Op::Patch {
                        id: 3,
                        patch: Patch {
                            set: BTreeMap::from([(2, b"y".to_vec())]),
                            ..Patch::default()
                        },
                    },
                ],
            )
            .encode(),
        ),
        (
            "root-removed-header-keeps-it",
            delta(1, vec![Op::Remove { id: 1 }]).encode(),
        ),
        (
            "wrong-base-version",
            Delta {
                base_version: 9,
                version: 11,
                root: 1,
                ops: vec![],
            }
            .encode(),
        ),
        (
            "ops-at-equal-versions",
            Delta {
                base_version: 10,
                version: 10,
                root: 1,
                ops: vec![Op::Patch {
                    id: 3,
                    patch: set(b"x"),
                }],
            }
            .encode(),
        ),
        ("unknown-op-kind", {
            let mut bytes = delta(1, vec![Op::Remove { id: 4 }]).encode();
            bytes[28..32].copy_from_slice(&9u32.to_le_bytes());
            bytes
        }),
        ("trailing-byte", {
            let mut bytes = delta(1, vec![]).encode();
            bytes.push(0);
            bytes
        }),
        ("full-tree-magic", base().encode()),
    ];
    for (name, bytes) in cases {
        assert!(
            Delta::decode(&bytes)
                .and_then(|d| d.apply(&base(), 10))
                .is_err(),
            "refusal vector {name} applies"
        );
        out += &format!("refuse {name} {}\n", hex(&bytes));
    }

    // A base whose child has a smaller id than its parent, so a remove of
    // the still-attached child runs before the remove of its detached
    // parent. Without rule 5's "no present node's child", the parent's
    // remove would leave a valid tree behind.
    let mut second = Tree {
        root: 1,
        nodes: BTreeMap::new(),
    };
    second.nodes.insert(1, node(NodeRole::Window, &[5]));
    second.nodes.insert(5, node(NodeRole::Group, &[3]));
    let mut ok = node(NodeRole::Button, &[]);
    ok.properties.insert(1, b"OK".to_vec());
    second.nodes.insert(3, ok);
    second.validate().unwrap();
    out += &format!("base 10 {}\n", hex(&second.encode()));
    // Setting and unsetting a property the node has: refused, not read as
    // "unset it" or as "set it".
    let d = delta(
        1,
        vec![Op::Patch {
            id: 3,
            patch: Patch {
                set: BTreeMap::from([(1, b"x".to_vec())]),
                unset: BTreeSet::from([1]),
                ..Patch::default()
            },
        }],
    );
    assert_eq!(d.apply(&second, 10), Err(TreeError::BadPatch { id: 3 }));
    out += &format!(
        "refuse set-and-unset-a-present-property {}\n",
        hex(&d.encode())
    );
    let d = delta(
        1,
        vec![
            splice(1, 0, 1, &[]),
            Op::Remove { id: 3 },
            Op::Remove { id: 5 },
        ],
    );
    assert_eq!(d.apply(&second, 10), Err(TreeError::BadRemove { id: 3 }));
    out += &format!(
        "refuse remove-attached-before-its-parent {}\n",
        hex(&d.encode())
    );
    out
}

/// **The vectors on disk are this crate's output, byte for byte.** A change
/// to the writer, the differ or the generator shows up here first; bless it
/// with `cargo xtask bless --filter golden_delta_vectors` (which sets
/// `VITRIN_REGEN_GOLDEN=1`), and the SDK's replay then has to agree with it.
#[test]
fn golden_delta_vectors() {
    let built = golden_vectors();
    // Regeneration rewrites the file and then asserts like any run, as every
    // golden here does: a test body that returns early is a skip.
    if std::env::var_os("VITRIN_REGEN_GOLDEN").is_some() {
        std::fs::write(VECTORS, &built).expect("write the vectors");
    }
    let on_disk = std::fs::read_to_string(VECTORS).expect(
        "sdk/python/tests/golden/tree_deltas.txt is missing; \
         regenerate it with `cargo xtask bless --filter golden_delta_vectors`",
    );
    assert!(
        on_disk == built,
        "sdk/python/tests/golden/tree_deltas.txt is stale; regenerate it with \
         `cargo xtask bless --filter golden_delta_vectors` and review the diff"
    );
}
