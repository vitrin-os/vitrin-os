// SPDX-License-Identifier: MPL-2.0
//! Core-owned node identity across trees: Q2's v0 posture (P2.2.1).
//!
//! A shim numbers the records of every payload it pushes by preorder
//! position, so a payload's ids mean nothing in the next payload
//! (`docs/protocol/12-semantic-nodes.md`: "identity across trees is E2.2's,
//! and it is core-owned"). This module is that identity. For each tree a
//! view commits it assigns every node a **core id**: either the id the same
//! node held in the previous tree, or a fresh one. An old id that is not
//! carried forward is **invalidated**, explicitly, and never handed out
//! again for this view.
//!
//! # The tiers
//!
//! | Tier | Evidence | Carries an id when |
//! |---|---|---|
//! | 1. source key | the shim's `source_key`: the toolkit's own object (for AT-SPI, bus name and object path) | the key is in both trees, once in each, and the role is equal |
//! | 2. fingerprint | the node's own content (role, name, value, its children's roles and names) and the same for every ancestor up to the root | the fingerprint occurs exactly once in the old tree and exactly once in the new |
//! | 3. invalidation | nothing resolves | never: the old id is invalidated, the node gets a fresh id |
//!
//! **Why the key needs the role too.** An equal key says the toolkit still
//! holds the same object, not that the object still shows the same element.
//! A toolkit that reuses an object for another element of another role is
//! caught; one that reuses it for another element of the same role is not.
//! The prose page says so where it defines the key.
//!
//! **The fingerprint.** Three pieces, each compared byte for byte (they are
//! interned, never hashed, so no collision can bind two different nodes):
//!
//! - `local(n)` = (role, name);
//! - `content(n)` = (`local(n)`, n's `value`, and the ordered list of
//!   `local(c)` for n's children): what a node shows of itself and of what
//!   it holds;
//! - `fp(n)` = (`content(n)`, `fp(parent)`), and for the root
//!   (`content(root)`): the node's content and its place, which is the
//!   content of every ancestor up to the root.
//!
//! So tier 2 carries an id only across a re-render that rebuilt the node
//! **identically**, in an identical context. That is deliberately strict,
//! and the false-identification count the corpus asserts at exactly zero
//! is what it buys (R2.5: once `node:` names a grant's resource, a wrong
//! binding is an authority redirection, not an ergonomics bug). An unnamed
//! container is the reason for `content(n)` and not just `local(n)`: a
//! re-render that replaces one card with another leaves an unnamed section
//! in the same slot, and only what it holds says it is another card. What
//! the strictness costs, and therefore what the honest degradation is,
//! under a full re-render (an in-place change keeps its source key and
//! never reaches tier 2):
//!
//! - a node whose name or text changed gets a fresh id, and so does every
//!   node below it;
//! - an insert, a removal or a reorder in a parent changes the parent's
//!   content, so the parent and every node below it get fresh ids;
//! - a renamed child changes its parent's content in the same way.
//!
//! **What is deliberately not in it.** The sibling index: it is what moves
//! when a list gains a row, and two siblings that differ by index alone are
//! twins, the one case where binding by position names the wrong element.
//! Twins are left ambiguous instead and get fresh ids. Not states or
//! bounds: a check box that is checked, or a button that moves, is the same
//! element. Not `description`: the corpus carries its ground truth there,
//! and the fingerprint must not see the answer.
//!
//! **What no tier can tell apart.** Two elements that agree in every field
//! the fingerprint reads, at the same place, one replacing the other in a
//! re-render: nothing in the tree distinguishes them, so the core carries
//! the id. Neither could an observer reading the tree, but an agent holding
//! the id is now pointed at the replacement.
//!
//! **Uniqueness is counted over the whole tree**, not over the nodes tier 1
//! left unbound. A node whose twin was bound by key is still a twin: an
//! element that disappeared and an identical one that appeared beside the
//! survivor must not be bound to each other.
//!
//! # What this module does not decide
//!
//! What an observer receives. The core still serves the payload as the
//! shim committed it (P2.1.6); serving core ids, and the `NodeInvalidated`
//! an agent's held reference raises, are P2.2.3–P2.2.5's. This module is
//! the decision they serve, measured offline against a recorded Firefox
//! corpus (`tests/fixtures/identity/`, and the `corpus` tests below).

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::HashMap;
use std::fmt;

use super::payload::Tree;

/// Which tier carried a node's id, or that none did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tier {
    SourceKey,
    Fingerprint,
    Fresh,
}

/// One tree's identity: the core id of every node, in the tree's record
/// order, and the ids the previous tree held that this one does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rebind {
    pub ids: Vec<u32>,
    pub tiers: Vec<Tier>,
    /// Ascending.
    pub invalidated: Vec<u32>,
}

/// The view has handed out every `u32` id. Ids are never reused within a
/// view, so the view's identity cannot continue; what the core does then
/// (refuse the tree, end the view) is the serving side's decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Exhausted;

impl fmt::Display for Exhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("every node id of this view has been handed out")
    }
}

/// One view's node identity: the previous tree and the ids it holds.
#[derive(Debug)]
pub(crate) struct Identity {
    /// The next fresh id. Never 0 (the payload's "no node"), never reused;
    /// a `u64` so that handing out `u32::MAX` itself cannot overflow it.
    next: u64,
    prev: Option<(Tree, Vec<u32>)>,
}

impl Default for Identity {
    fn default() -> Self {
        Identity {
            next: 1,
            prev: None,
        }
    }
}

impl Identity {
    pub fn new() -> Self {
        Self::default()
    }

    /// The source is gone (the shim connection closed). Its keys name
    /// nothing any more and its app's elements are not the next app's, so
    /// every id is invalidated; the count continues, so none is reused.
    pub fn reset(&mut self) -> Vec<u32> {
        let mut out = self.prev.take().map(|(_, ids)| ids).unwrap_or_default();
        out.sort_unstable();
        out
    }

    /// Assign core ids to `tree`, the view's next committed tree.
    pub fn rebind(&mut self, tree: Tree) -> Result<Rebind, Exhausted> {
        let n = tree.nodes.len();
        let mut carried: Vec<Option<(u32, Tier)>> = vec![None; n];
        let mut invalidated = Vec::new();
        if let Some((old, old_ids)) = &self.prev {
            let mut taken = vec![false; old.nodes.len()];
            // Tier 1: the source key, with an equal role.
            let old_keys = unique_keys(old);
            for (k, i) in unique_keys(&tree) {
                if let Some(&o) = old_keys.get(k) {
                    if old.nodes[o].role == tree.nodes[i].role {
                        carried[i] = Some((old_ids[o], Tier::SourceKey));
                        taken[o] = true;
                    }
                }
            }
            // Tier 2: the fingerprint, unique in both trees.
            let mut interner = Interner::default();
            let old_fp = fingerprints(old, &mut interner);
            let new_fp = fingerprints(&tree, &mut interner);
            let mut once_in_old: HashMap<u32, Option<usize>> = HashMap::new();
            for (o, &f) in old_fp.iter().enumerate() {
                once_in_old
                    .entry(f)
                    .and_modify(|e| *e = None)
                    .or_insert(Some(o));
            }
            let mut count_new: HashMap<u32, u32> = HashMap::new();
            for &f in &new_fp {
                *count_new.entry(f).or_default() += 1;
            }
            for (i, &f) in new_fp.iter().enumerate() {
                if carried[i].is_some() || count_new[&f] != 1 {
                    continue;
                }
                if let Some(Some(o)) = once_in_old.get(&f) {
                    if !taken[*o] {
                        carried[i] = Some((old_ids[*o], Tier::Fingerprint));
                        taken[*o] = true;
                    }
                }
            }
            invalidated = old_ids
                .iter()
                .zip(&taken)
                .filter(|(_, &t)| !t)
                .map(|(&id, _)| id)
                .collect();
            invalidated.sort_unstable();
        }

        let fresh = carried.iter().filter(|c| c.is_none()).count() as u64;
        if self.next + fresh > u64::from(u32::MAX) + 1 {
            return Err(Exhausted);
        }
        let mut ids = Vec::with_capacity(n);
        let mut tiers = Vec::with_capacity(n);
        for c in carried {
            match c {
                Some((id, tier)) => {
                    ids.push(id);
                    tiers.push(tier);
                }
                None => {
                    ids.push(self.next as u32);
                    tiers.push(Tier::Fresh);
                    self.next += 1;
                }
            }
        }
        self.prev = Some((tree, ids.clone()));
        Ok(Rebind {
            ids,
            tiers,
            invalidated,
        })
    }
}

/// Source key -> node index, for the keys that occur exactly once. A key
/// on two records names neither: the prose page has the core treat both as
/// keyless.
fn unique_keys(tree: &Tree) -> HashMap<&[u8], usize> {
    let mut seen: HashMap<&[u8], Option<usize>> = HashMap::new();
    for (i, node) in tree.nodes.iter().enumerate() {
        if let Some(k) = node.source_key() {
            seen.entry(k).and_modify(|e| *e = None).or_insert(Some(i));
        }
    }
    seen.into_iter()
        .filter_map(|(k, v)| v.map(|i| (k, i)))
        .collect()
}

/// Exact interning: equal keys get equal small ids, different keys
/// different ones. Shared by the two trees of one rebind, so their ids
/// compare.
#[derive(Default)]
struct Interner {
    locals: HashMap<(u32, Vec<u8>), u32>,
    contents: HashMap<(u32, Vec<u8>, Vec<u32>), u32>,
    fps: HashMap<(u32, Option<u32>), u32>,
}

fn intern<K: std::hash::Hash + Eq>(map: &mut HashMap<K, u32>, key: K) -> u32 {
    let next = map.len() as u32;
    *map.entry(key).or_insert(next)
}

/// `fp(n)` for every node, by index.
fn fingerprints(tree: &Tree, interner: &mut Interner) -> Vec<u32> {
    let n = tree.nodes.len();
    let local: Vec<u32> = tree
        .nodes
        .iter()
        .map(|node| {
            let name = node.name().unwrap_or_default().to_vec();
            intern(&mut interner.locals, (node.role, name))
        })
        .collect();
    let content: Vec<u32> = tree
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let value = node.value().unwrap_or_default().to_vec();
            let kids = node.children.iter().map(|&c| local[c]).collect();
            intern(&mut interner.contents, (local[i], value, kids))
        })
        .collect();
    let mut fp = vec![0u32; n];
    // Preorder: a parent's fingerprint is known before its children's.
    for i in tree.preorder() {
        let up = tree.nodes[i].parent.map(|p| fp[p]);
        fp[i] = intern(&mut interner.fps, (content[i], up));
    }
    fp
}

#[cfg(test)]
impl Identity {
    /// Start the fresh-id count at `next`, to reach the end of the range.
    fn starting_at(next: u32) -> Self {
        Identity {
            next: u64::from(next),
            prev: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::payload::Node;
    use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};

    /// A test tree, written as (depth, role, name, key) lines in preorder.
    fn tree(spec: &[(usize, NodeRole, &str, &str)]) -> Tree {
        let mut nodes: Vec<Node> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        for (i, &(depth, role, name, key)) in spec.iter().enumerate() {
            stack.truncate(depth);
            let parent = stack.last().copied();
            let mut properties = Vec::new();
            if !name.is_empty() {
                properties.push((NodeProperty::Name.to_wire(), name.as_bytes().to_vec()));
            }
            if !key.is_empty() {
                properties.push((NodeProperty::SourceKey.to_wire(), key.as_bytes().to_vec()));
            }
            nodes.push(Node {
                id: i as u32 + 1,
                role: role.to_wire(),
                bounds: None,
                states: vec![],
                children: vec![],
                parent,
                properties,
            });
            if let Some(p) = parent {
                nodes[p].children.push(i);
            }
            stack.push(i);
        }
        // Through the bytes and back, so every test tree is a well-formed
        // payload and not just a struct the reader would refuse.
        let t = Tree {
            root: (!nodes.is_empty()).then_some(0),
            nodes,
        };
        crate::semantic::payload::decode(&crate::semantic::payload::encode(&t)).unwrap()
    }

    use NodeRole::{Button, CheckBox, Heading, List, ListItem, Window};

    #[test]
    fn the_first_tree_is_all_fresh_and_ids_count_from_one() {
        let mut id = Identity::new();
        let r = id
            .rebind(tree(&[(0, Window, "w", "k0"), (1, Button, "Go", "k1")]))
            .unwrap();
        assert_eq!(r.ids, vec![1, 2]);
        assert_eq!(r.tiers, vec![Tier::Fresh, Tier::Fresh]);
        assert!(r.invalidated.is_empty());
    }

    #[test]
    fn an_equal_key_carries_the_id_through_a_rename_and_a_move() {
        let mut id = Identity::new();
        id.rebind(tree(&[
            (0, Window, "w", "k0"),
            (1, Button, "One", "k1"),
            (1, Button, "Two", "k2"),
        ]))
        .unwrap();
        // k2 renamed and moved before k1; a new node k3.
        let r = id
            .rebind(tree(&[
                (0, Window, "w", "k0"),
                (1, Button, "Deux", "k2"),
                (1, Button, "One", "k1"),
                (1, Button, "Three", "k3"),
            ]))
            .unwrap();
        assert_eq!(r.ids, vec![1, 3, 2, 4]);
        assert_eq!(r.tiers[..3], [Tier::SourceKey; 3]);
        assert!(r.invalidated.is_empty());
    }

    #[test]
    fn an_equal_key_with_another_role_is_not_the_same_node() {
        let mut id = Identity::new();
        id.rebind(tree(&[(0, Window, "w", "k0"), (1, Button, "Ok", "k1")]))
            .unwrap();
        // The toolkit reused k1 for a check box that also says "Ok". The
        // fingerprint differs too (role), so nothing carries it.
        let r = id
            .rebind(tree(&[(0, Window, "w", "k0"), (1, CheckBox, "Ok", "k1")]))
            .unwrap();
        assert_eq!(r.ids, vec![1, 3]);
        assert_eq!(r.invalidated, vec![2]);
    }

    #[test]
    fn a_duplicated_key_names_neither_record() {
        let mut id = Identity::new();
        id.rebind(tree(&[
            (0, Window, "w", "k0"),
            (1, Button, "A", "k1"),
            (1, Button, "A", "k2"),
        ]))
        .unwrap();
        // Both buttons arrive with key k1, and they are twins by
        // fingerprint: nothing may carry either.
        let r = id
            .rebind(tree(&[
                (0, Window, "w", "k0"),
                (1, Button, "A", "k1"),
                (1, Button, "A", "k1"),
            ]))
            .unwrap();
        assert_eq!(r.tiers[1..], [Tier::Fresh, Tier::Fresh]);
        assert_eq!(r.invalidated, vec![2, 3]);
    }

    /// A full re-render: every key new, the content the same. Unique nodes
    /// are carried by fingerprint; twins are not.
    #[test]
    fn a_rerender_carries_unique_nodes_by_fingerprint_and_leaves_twins() {
        let old = [
            (0, Window, "app", "a0"),
            (1, Heading, "Todo", "a1"),
            (1, List, "", "a2"),
            (2, ListItem, "milk", "a3"),
            (3, Button, "Delete", "a4"),
            (2, ListItem, "milk", "a5"),
            (3, Button, "Delete", "a6"),
            (2, ListItem, "bread", "a7"),
            (3, Button, "Delete", "a8"),
        ];
        let mut id = Identity::new();
        let first = id.rebind(tree(&old)).unwrap();
        let new: Vec<_> = old
            .iter()
            .map(|&(d, r, n, k)| (d, r, n, if k == "a0" { k } else { "b" }))
            .collect();
        // Keys are "b" on all but the root: duplicates, so keyless.
        let r = id.rebind(tree(&new)).unwrap();
        let t = &r.tiers;
        assert_eq!(t[0], Tier::SourceKey);
        assert_eq!(t[1], Tier::Fingerprint, "the heading");
        assert_eq!(t[2], Tier::Fingerprint, "the list: same items, same order");
        assert_eq!(t[3..7], [Tier::Fresh; 4], "the two milk items are twins");
        assert_eq!(t[7..], [Tier::Fingerprint; 2], "bread and its button");
        assert_eq!(r.ids[7..], first.ids[7..]);
    }

    /// R2.5's case: a re-render replaces one card with another that looks
    /// the same below the heading. "Buy" must not move to the new card.
    #[test]
    fn a_replaced_card_does_not_inherit_the_old_cards_button() {
        let mut id = Identity::new();
        let first = id
            .rebind(tree(&[
                (0, Window, "app", "r"),
                (1, ListItem, "", "s1"),
                (2, Heading, "Basic", "h1"),
                (2, List, "", "d1"),
                (3, Button, "Buy", "b1"),
            ]))
            .unwrap();
        let r = id
            .rebind(tree(&[
                (0, Window, "app", "r"),
                (1, ListItem, "", "s2"),
                (2, Heading, "Pro", "h2"),
                (2, List, "", "d2"),
                (3, Button, "Buy", "b2"),
            ]))
            .unwrap();
        // The card has the same role and name and sits in the same slot, but
        // what it holds says it is another card: nothing in it is carried.
        assert_eq!(r.tiers[1..], [Tier::Fresh; 4]);
        assert!(r.invalidated.contains(&first.ids[4]), "the old Buy is invalidated");
    }

    /// Uniqueness is counted over the whole tree: a twin bound by key still
    /// makes its fingerprint ambiguous for the unbound one.
    #[test]
    fn a_twin_bound_by_key_keeps_the_other_twin_ambiguous() {
        let mut id = Identity::new();
        id.rebind(tree(&[
            (0, Window, "app", "r"),
            (1, Button, "Ok", "x"),
            (1, Button, "Ok", "y"),
        ]))
        .unwrap();
        // x survives by key; y is gone and an identical z appears.
        let r = id
            .rebind(tree(&[
                (0, Window, "app", "r"),
                (1, Button, "Ok", "x"),
                (1, Button, "Ok", "z"),
            ]))
            .unwrap();
        assert_eq!(r.tiers[1], Tier::SourceKey);
        assert_eq!(r.tiers[2], Tier::Fresh);
        assert_eq!(r.invalidated, vec![3]);
    }

    #[test]
    fn ids_are_never_reused_and_a_reset_invalidates_everything() {
        let mut id = Identity::new();
        let a = id
            .rebind(tree(&[(0, Window, "w", "k0"), (1, Button, "A", "k1")]))
            .unwrap();
        let b = id
            .rebind(tree(&[(0, Window, "w", "k0"), (1, CheckBox, "B", "k2")]))
            .unwrap();
        assert_eq!(b.ids, vec![1, 3]);
        assert_eq!(id.reset(), vec![1, 3]);
        let c = id
            .rebind(tree(&[(0, Window, "w", "k0"), (1, Button, "A", "k1")]))
            .unwrap();
        assert_eq!(c.ids, vec![4, 5], "after a reset nothing carries, nothing repeats");
        assert!(c.invalidated.is_empty());
        let all: Vec<u32> = [a.ids, b.ids, c.ids].concat();
        let mut dedup = all.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn running_out_of_ids_is_an_error_not_a_wrap() {
        let mut id = Identity::starting_at(u32::MAX - 1);
        let spec = [(0, Window, "w", "k0"), (1, Button, "A", "k1")];
        assert_eq!(id.rebind(tree(&spec)).unwrap().ids, vec![u32::MAX - 1, u32::MAX]);
        // Nothing fresh needed: still fine.
        assert!(id.rebind(tree(&spec)).is_ok());
        // One fresh id needed, none left.
        let more = [(0, Window, "w", "k0"), (1, Button, "A", "k1"), (1, Button, "B", "k2")];
        assert_eq!(id.rebind(tree(&more)), Err(Exhausted));
    }

    #[test]
    fn the_empty_tree_invalidates_everything() {
        let mut id = Identity::new();
        id.rebind(tree(&[(0, Window, "w", "k0")])).unwrap();
        let r = id.rebind(Tree::default()).unwrap();
        assert!(r.ids.is_empty());
        assert_eq!(r.invalidated, vec![1]);
    }
}
