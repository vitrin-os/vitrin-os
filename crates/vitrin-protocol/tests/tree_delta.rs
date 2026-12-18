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
