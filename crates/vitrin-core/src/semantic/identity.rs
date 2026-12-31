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
//! | 1. source key | the shim's `source_key`: the toolkit's own object, as opaque bytes the core only compares | the key is in both trees, once in each, and the role is equal |
//! | 2. fingerprint | the node's content (role, name, value, and its children's content, to the leaves) and the same for every ancestor up to the nearest one tier 1 carried, or the root | the two nodes' source keys do not differ, the fingerprint occurs exactly once in the old tree and exactly once in the new, and the node is no twin: its fingerprint without anchors is unique in its own tree too |
//! | 3. invalidation | nothing resolves | never: the old id is invalidated, the node gets a fresh id |
//!
//! **Why the key needs the role too.** An equal key says the toolkit still
//! holds the same object, not that the object still shows the same element.
//! A toolkit that reuses an object for another element of another role is
//! caught; one that reuses it for another element of the same role is not,
//! and keeps its id. What catches an act aimed at the old element is the
//! node's epoch, which moves when the text that names it does
//! ([`super::naming`]).
//!
//! **The fingerprint.** Three pieces, each compared byte for byte (they are
//! interned, never hashed, so no collision can bind two different nodes):
//!
//! - `local(n)` = (role, name);
//! - `content(n)` = (`local(n)`, n's `value`, and the ordered list of
//!   `content(c)` for n's children): what a node shows of itself and of
//!   everything it holds, however deep;
//! - `fp(n)` = (`content(n)`, `up(parent)`), and for the root
//!   (`content(root)`), where `up(p)` is p's core id when tier 1 carried p,
//!   and `fp(p)` otherwise: the node's content and its place, which is the
//!   content of every ancestor up to the nearest **anchor**, an ancestor
//!   tier 1 says is the same object in both trees (or up to the root).
//!
//! The anchor is what makes a re-render of one region independent of the
//! rest of the page. A single-page app that rebuilds `#app` by `innerHTML`
//! keeps `#app` itself (same object, same key), so a heading that changes
//! its count beside a list says nothing about the list's items.
//!
//! So tier 2 carries an id only across a re-render that rebuilt the node
//! **identically**, in an identical context. That is deliberately strict,
//! and the false-identification count the corpus asserts at exactly zero
//! is what it buys (R2.5: once `node:` names a grant's resource, a wrong
//! binding is an authority redirection, not an ergonomics bug). An unnamed
//! container is the reason for `content(n)` and not just `local(n)`: a
//! re-render that replaces one card with another leaves an unnamed section
//! in the same slot, and only what it holds says it is another card.
//!
//! **Why a differing key refuses it.** Two different keys say the toolkit
//! holds two different objects, and a match by content is then a guess that
//! the new one stands for the old. On real Firefox the guess was wrong
//! (GHSA-xrf2-jw24-f5hh): a page replaced its "Delete draft.txt?" dialog by
//! "Delete thesis.txt?" with the same layout, the second Delete got the
//! first one's id, and a click aimed at the first was performed on the
//! second. The content then stopped at a node's direct children, and the
//! file name sat one level below them. Reading the whole subtree closes that
//! page but not the class: text beside a rebuilt group, under an anchor, is
//! outside every fingerprint in the group. So where there are keys they
//! decide, and tier 2 serves the sources that send none. The shim keys every
//! node of a toolkit it reads, so there a re-render invalidates every node it
//! rebuilt.
//!
//! What the strictness costs a source without keys, and therefore what the
//! honest degradation is, under a full re-render:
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
//! **Anchors match; they never disambiguate.** The anchored fingerprint
//! is what has to be equal across the two trees, but a node is bindable
//! only if its fingerprint **without** anchors is unique in its own tree as
//! well. Otherwise anchoring defeats the twin rule: in a table whose rows
//! differ only in their cells' values, the rows tier 1 carried set their
//! cells apart, and the cells of the one row that was not carried would
//! look unique by elimination and bind to whatever new row sits in the
//! same slot. The corpus caught exactly that (a row half gone from the tree,
//! its cells bound to the row appended after it) before this rule existed.
//!
//! **Uniqueness is counted over the whole tree**, not over the nodes tier 1
//! left unbound. A node whose twin was bound by key is still a twin: an
//! element that disappeared and an identical one that appeared beside the
//! survivor must not be bound to each other.
//!
//! # Where it runs
//!
//! On the serving path: [`LatchBase::prepare`](super::LatchBase::prepare) rebinds
//! every pushed tree before it swaps it in, so the tree a view stores, the
//! trees it retains as delta bases and every reply an observer receives
//! carry core ids, never the shim's preorder positions. An id this module
//! invalidates is absent from the next tree, so a delta removes it and a
//! full tree lacks it: that absence is what an agent's held reference
//! raises `NodeInvalidated` on (P2.2.5).
//!
//! The previous tree is the slot's own, already in core ids, so nothing
//! here keeps a second copy: [`Identity`] is the view's id counter alone.
//! The decision is measured offline against a recorded Firefox corpus
//! (`tests/fixtures/identity/`, and the `corpus` tests below).

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use vitrin_protocol::generated::vitrin_view::NodeProperty;
use vitrin_protocol::tree::{Node, Tree};

use super::rows::FIRST_ROW_ID;

/// Which tier carried a node's id, or that none did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tier {
    SourceKey,
    Fingerprint,
    Fresh,
}

/// One tree's identity: the tree in core ids, and what decided them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rebind {
    /// The pushed tree with every id replaced by its core id: the same
    /// nodes, the same shape, the same order of children.
    pub tree: Tree,
    /// The core id of each node, in the pushed tree's record order
    /// (ascending payload id).
    #[cfg_attr(not(test), allow(dead_code))]
    pub ids: Vec<u32>,
    /// The tier that decided each of [`Self::ids`].
    pub tiers: Vec<Tier>,
    /// The previous tree's ids this one does not carry. Ascending.
    pub invalidated: Vec<u32>,
}

/// The view has handed out every `u32` id. Ids are never reused within a
/// view, so the view's identity cannot continue; the slot then empties, as
/// it does for a spent epoch ([`TreeSlot::finish`](super::TreeSlot::finish)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Exhausted;

impl fmt::Display for Exhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("every node id of this view has been handed out")
    }
}

/// One view's node identity: the next id it hands out. The previous tree
/// is the caller's (the slot's current tree), passed to every rebind.
#[derive(Debug, Clone)]
pub(crate) struct Identity {
    /// The next fresh id. Never 0 (the payload's "no node"), never reused;
    /// a `u64` so that adding to it cannot overflow. The ids end where the ones
    /// of rows an app has not drawn begin ([`FIRST_ROW_ID`]).
    next: u64,
}

impl Default for Identity {
    fn default() -> Self {
        Identity { next: 1 }
    }
}

/// A tree indexed for the tiers: its nodes in record order (ascending id),
/// with parent and children as indices into that order.
struct Indexed<'a> {
    ids: Vec<u32>,
    nodes: Vec<&'a Node>,
    children: Vec<Vec<usize>>,
    parent: Vec<Option<usize>>,
    root: Option<usize>,
}

impl<'a> Indexed<'a> {
    fn new(tree: &'a Tree) -> Self {
        let ids: Vec<u32> = tree.nodes.keys().copied().collect();
        let at: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        let nodes: Vec<&Node> = tree.nodes.values().collect();
        let children: Vec<Vec<usize>> = nodes
            .iter()
            .map(|n| n.children.iter().map(|c| at[c]).collect())
            .collect();
        let mut parent = vec![None; nodes.len()];
        for (p, kids) in children.iter().enumerate() {
            for &c in kids {
                parent[c] = Some(p);
            }
        }
        let root = at.get(&tree.root).copied();
        Indexed {
            ids,
            nodes,
            children,
            parent,
            root,
        }
    }

    fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Indices in depth-first preorder from the root: parents before their
    /// children, siblings in document order.
    fn preorder(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.len());
        let mut stack: Vec<usize> = self.root.into_iter().collect();
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.children[i].iter().rev());
        }
        out
    }
}

fn property(node: &Node, id: NodeProperty) -> Option<&[u8]> {
    node.properties.get(&id.to_wire()).map(Vec::as_slice)
}

impl Identity {
    /// Assign core ids to `tree`, the view's next committed tree, given
    /// `prev`, the view's tree before it **in core ids** (`None` for the
    /// first tree, or once the source went away: then nothing carries).
    /// `tree` is read and well-formed (it passed the reader).
    pub fn rebind(&mut self, prev: Option<&Tree>, tree: Tree) -> Result<Rebind, Exhausted> {
        let new = Indexed::new(&tree);
        let n = new.len();
        let mut carried: Vec<Option<(u32, Tier)>> = vec![None; n];
        let mut invalidated = Vec::new();
        if let Some(prev) = prev {
            let old = Indexed::new(prev);
            let old_ids = &old.ids;
            let mut taken = vec![false; old.len()];
            // Tier 1: the source key, with an equal role.
            let old_keys = unique_keys(&old);
            for (k, i) in unique_keys(&new) {
                if let Some(&o) = old_keys.get(k) {
                    if old.nodes[o].role == new.nodes[i].role {
                        carried[i] = Some((old_ids[o], Tier::SourceKey));
                        taken[o] = true;
                    }
                }
            }
            // Tier 2: the fingerprint, unique in both trees, anchored at
            // what tier 1 carried (the same core id on both sides), and only
            // where the source keys do not say it is another object.
            let mut old_anchor = vec![None; old.len()];
            let mut new_anchor = vec![None; n];
            for (i, c) in carried.iter().enumerate() {
                if let Some((core, _)) = c {
                    new_anchor[i] = Some(*core);
                }
            }
            for (o, &t) in taken.iter().enumerate() {
                if t {
                    old_anchor[o] = Some(old_ids[o]);
                }
            }
            let mut interner = Interner::default();
            let old_fp = fingerprints(&old, &old_anchor, &mut interner);
            let new_fp = fingerprints(&new, &new_anchor, &mut interner);
            // And without anchors: a node is bindable only if it is told
            // apart from every other node of its own tree by content and
            // place alone. Anchors may match across trees, but they must
            // never make a twin look unique: a key-carried twin's anchor
            // sets its subtree apart, and would leave the subtree of an
            // uncarried twin "unique" by elimination.
            let no_anchor = |len| vec![None; len];
            let old_plain = once(&fingerprints(&old, &no_anchor(old.len()), &mut interner));
            let new_plain = once(&fingerprints(&new, &no_anchor(n), &mut interner));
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
                if carried[i].is_some() || count_new[&f] != 1 || !new_plain[i] {
                    continue;
                }
                if let Some(Some(o)) = once_in_old.get(&f) {
                    let same_source = property(old.nodes[*o], NodeProperty::SourceKey)
                        == property(new.nodes[i], NodeProperty::SourceKey);
                    if !taken[*o] && old_plain[*o] && same_source {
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
        if self.next + fresh > u64::from(FIRST_ROW_ID) {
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
        drop(new);
        let tree = relabel(tree, &ids);
        Ok(Rebind {
            tree,
            ids,
            tiers,
            invalidated,
        })
    }
}

/// `tree` with the node at record position `i` renamed `ids[i]`, in its
/// key, in its parent's child list and as the root. `ids` is a bijection
/// onto ids that are nonzero and distinct (carried ones are each taken
/// once, fresh ones are above every id ever handed out; an app's undrawn rows
/// are numbered from [`FIRST_ROW_ID`]), so the result is a well-formed tree of
/// the same shape.
pub(super) fn relabel(tree: Tree, ids: &[u32]) -> Tree {
    let to: HashMap<u32, u32> = tree
        .nodes
        .keys()
        .copied()
        .zip(ids.iter().copied())
        .collect();
    let root = to.get(&tree.root).copied().unwrap_or(0);
    let nodes: BTreeMap<u32, Node> = tree
        .nodes
        .into_iter()
        .map(|(id, mut node)| {
            for c in &mut node.children {
                *c = to[c];
            }
            (to[&id], node)
        })
        .collect();
    let out = Tree { root, nodes };
    debug_assert_eq!(
        out.validate(),
        Ok(()),
        "a relabel keeps the tree well-formed"
    );
    out
}

/// For each node, whether its fingerprint occurs exactly once in `fps`.
fn once(fps: &[u32]) -> Vec<bool> {
    let mut count: HashMap<u32, u32> = HashMap::new();
    for &f in fps {
        *count.entry(f).or_default() += 1;
    }
    fps.iter().map(|f| count[f] == 1).collect()
}

/// Source key -> node index, for the keys that occur exactly once. A key
/// on two records names neither: the prose page has the core treat both as
/// keyless.
fn unique_keys<'a>(tree: &Indexed<'a>) -> HashMap<&'a [u8], usize> {
    let mut seen: HashMap<&[u8], Option<usize>> = HashMap::new();
    for (i, node) in tree.nodes.iter().enumerate() {
        if let Some(k) = property(node, NodeProperty::SourceKey) {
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
    /// (local, value, the children's contents).
    contents: HashMap<(u32, Vec<u8>, Vec<u32>), u32>,
    /// (content, the parent's place): `Up::Anchor(core id)` or
    /// `Up::Fp(fp)`, `None` for the root.
    fps: HashMap<(u32, Option<Up>), u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Up {
    Anchor(u32),
    Fp(u32),
}

fn intern<K: std::hash::Hash + Eq>(map: &mut HashMap<K, u32>, key: K) -> u32 {
    let next = map.len() as u32;
    *map.entry(key).or_insert(next)
}

/// `fp(n)` for every node, by index. `anchor[i]` is the core id tier 1
/// carried for node i, if it did.
fn fingerprints(tree: &Indexed<'_>, anchor: &[Option<u32>], interner: &mut Interner) -> Vec<u32> {
    let n = tree.len();
    let local: Vec<u32> = tree
        .nodes
        .iter()
        .map(|node| {
            let name = property(node, NodeProperty::Name)
                .unwrap_or_default()
                .to_vec();
            intern(&mut interner.locals, (node.role, name))
        })
        .collect();
    let order = tree.preorder();
    let mut content = vec![0u32; n];
    // Backwards: the children's contents are known before their parent's.
    for &i in order.iter().rev() {
        let value = property(tree.nodes[i], NodeProperty::Value)
            .unwrap_or_default()
            .to_vec();
        let kids = tree.children[i].iter().map(|&c| content[c]).collect();
        content[i] = intern(&mut interner.contents, (local[i], value, kids));
    }
    let mut fp = vec![0u32; n];
    // Forwards: a parent's fingerprint is known before its children's.
    for i in order {
        let up = tree.parent[i].map(|p| anchor[p].map_or(Up::Fp(fp[p]), Up::Anchor));
        fp[i] = intern(&mut interner.fps, (content[i], up));
    }
    fp
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A view's identity as the slot drives it: the counter, and the
    /// previous tree in core ids.
    pub(crate) struct View {
        id: Identity,
        prev: Option<Tree>,
    }

    impl View {
        pub fn new() -> Self {
            View {
                id: Identity::default(),
                prev: None,
            }
        }

        /// Start the fresh-id count at `next`, to reach the end of the range.
        pub fn starting_at(next: u32) -> Self {
            View {
                id: Identity {
                    next: u64::from(next),
                },
                prev: None,
            }
        }

        pub fn rebind(&mut self, tree: Tree) -> Result<Rebind, Exhausted> {
            let r = self.id.rebind(self.prev.as_ref(), tree)?;
            self.prev = Some(r.tree.clone());
            Ok(r)
        }

        /// The source is gone: every id it held, ascending, and nothing
        /// carries into the next tree.
        pub fn reset(&mut self) -> Vec<u32> {
            self.prev
                .take()
                .map(|t| t.nodes.keys().copied().collect())
                .unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::View;
    use super::*;
    use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};

    /// A test tree, written as (depth, role, name, key) lines in preorder,
    /// numbered by preorder position from 1 as a shim numbers a payload.
    fn tree(spec: &[(usize, NodeRole, &str, &str)]) -> Tree {
        let mut nodes: BTreeMap<u32, Node> = BTreeMap::new();
        let mut stack: Vec<u32> = Vec::new();
        for (i, &(depth, role, name, key)) in spec.iter().enumerate() {
            let id = i as u32 + 1;
            stack.truncate(depth);
            let mut node = Node {
                role: role.to_wire(),
                ..Node::default()
            };
            if !name.is_empty() {
                node.properties
                    .insert(NodeProperty::Name.to_wire(), name.as_bytes().to_vec());
            }
            if !key.is_empty() {
                node.properties
                    .insert(NodeProperty::SourceKey.to_wire(), key.as_bytes().to_vec());
            }
            if let Some(p) = stack.last() {
                nodes.get_mut(p).unwrap().children.push(id);
            }
            nodes.insert(id, node);
            stack.push(id);
        }
        // Through the bytes and back, so every test tree is a well-formed
        // payload and not just a struct the reader would refuse.
        let t = Tree {
            root: if nodes.is_empty() { 0 } else { 1 },
            nodes,
        };
        Tree::decode(&t.encode()).unwrap()
    }

    /// A rebind's tree is the pushed one, renamed: same shape, same
    /// content, and its keys are exactly the ids reported.
    #[test]
    fn the_rebound_tree_is_the_pushed_tree_in_core_ids() {
        let mut id = View::new();
        let spec = [
            (0, Window, "w", "k0"),
            (1, Button, "One", "k1"),
            (1, Button, "Two", "k2"),
        ];
        id.rebind(tree(&spec)).unwrap();
        let pushed = tree(&[
            (0, Window, "w", "k0"),
            (1, Button, "New", "k9"),
            (1, Button, "Two", "k2"),
        ]);
        let r = id.rebind(pushed.clone()).unwrap();
        assert_eq!(r.ids, vec![1, 4, 3]);
        assert_eq!(r.tree.root, 1);
        assert_eq!(r.tree.nodes[&1].children, vec![4, 3], "child order kept");
        assert_eq!(r.tree.nodes[&4], pushed.nodes[&2]);
        assert_eq!(r.tree.nodes[&3], pushed.nodes[&3]);
        assert_eq!(r.tree.validate(), Ok(()));
        assert_eq!(r.invalidated, vec![2]);
    }

    use NodeRole::{Button, CheckBox, Heading, List, ListItem, Window};

    #[test]
    fn the_first_tree_is_all_fresh_and_ids_count_from_one() {
        let mut id = View::new();
        let r = id
            .rebind(tree(&[(0, Window, "w", "k0"), (1, Button, "Go", "k1")]))
            .unwrap();
        assert_eq!(r.ids, vec![1, 2]);
        assert_eq!(r.tiers, vec![Tier::Fresh, Tier::Fresh]);
        assert!(r.invalidated.is_empty());
    }

    #[test]
    fn an_equal_key_carries_the_id_through_a_rename_and_a_move() {
        let mut id = View::new();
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
        let mut id = View::new();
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
        let mut id = View::new();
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

    /// A full re-render from a source that keys only its root: unique nodes
    /// are carried by fingerprint; twins are not.
    #[test]
    fn a_rerender_carries_unique_nodes_by_fingerprint_and_leaves_twins() {
        let old = [
            (0, Window, "app", "a0"),
            (1, Heading, "Todo", ""),
            (1, List, "", ""),
            (2, ListItem, "milk", ""),
            (3, Button, "Delete", ""),
            (2, ListItem, "milk", ""),
            (3, Button, "Delete", ""),
            (2, ListItem, "bread", ""),
            (3, Button, "Delete", ""),
        ];
        let mut id = View::new();
        let first = id.rebind(tree(&old)).unwrap();
        let r = id.rebind(tree(&old)).unwrap();
        let t = &r.tiers;
        assert_eq!(t[0], Tier::SourceKey);
        assert_eq!(t[1], Tier::Fingerprint, "the heading");
        assert_eq!(t[2], Tier::Fingerprint, "the list: same items, same order");
        assert_eq!(t[3..7], [Tier::Fresh; 4], "the two milk items are twins");
        assert_eq!(t[7..], [Tier::Fingerprint; 2], "bread and its button");
        assert_eq!(r.ids[7..], first.ids[7..]);
    }

    /// GHSA-xrf2-jw24-f5hh: one dialog replaced by another of the same
    /// layout, the file name a level below the group beside the buttons'.
    fn dialog(file: &'static str, keys: [&'static str; 7]) -> Tree {
        tree(&[
            (0, Window, "app", "r"),
            (1, NodeRole::Dialog, "Confirm", keys[0]),
            (2, NodeRole::Group, "", keys[1]),
            (3, NodeRole::Paragraph, file, keys[2]),
            (2, NodeRole::Group, "", keys[3]),
            (3, Button, "Cancel", keys[4]),
            (3, Button, "Delete", keys[5]),
            (1, Button, "Help", keys[6]),
        ])
    }

    #[test]
    fn a_replaced_dialog_does_not_inherit_the_old_dialogs_button() {
        let new_keys = ["b1", "b2", "b3", "b4", "b5", "b6", "b7"];
        for (old, new) in [
            (["a1", "a2", "a3", "a4", "a5", "a6", "a7"], new_keys),
            ([""; 7], [""; 7]),
        ] {
            let mut id = View::new();
            let first = id.rebind(dialog("Delete draft.txt?", old)).unwrap();
            let r = id.rebind(dialog("Delete thesis.txt?", new)).unwrap();
            assert_eq!(r.tiers[1..7], [Tier::Fresh; 6], "keys {old:?}");
            assert!(r.invalidated.contains(&first.ids[6]), "the old Delete");
        }
    }

    /// What names a button may sit beside its group, under an ancestor the
    /// app kept, where no fingerprint in the group reads it. The keys say
    /// the group is another object, and nothing is guessed against them.
    #[test]
    fn a_fingerprint_never_binds_two_different_source_keys() {
        let page = |file: &'static str, keys: [&'static str; 3]| {
            tree(&[
                (0, Window, "app", "r"),
                (1, NodeRole::Paragraph, file, keys[0]),
                (1, NodeRole::Group, "", keys[1]),
                (2, Button, "Delete", keys[2]),
            ])
        };
        let mut id = View::new();
        id.rebind(page("draft.txt", ["a1", "a2", "a3"])).unwrap();
        let r = id.rebind(page("thesis.txt", ["b1", "b2", "b3"])).unwrap();
        assert_eq!(r.tiers[1..], [Tier::Fresh; 3]);
        // Nor a keyed node and an unkeyed one.
        let r = id.rebind(page("thesis.txt", ["", "", ""])).unwrap();
        assert_eq!(r.tiers[1..], [Tier::Fresh; 3]);
    }

    /// R2.5's case: a re-render replaces one card with another that looks
    /// the same below the heading. "Buy" must not move to the new card.
    #[test]
    fn a_replaced_card_does_not_inherit_the_old_cards_button() {
        let mut id = View::new();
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
        assert!(
            r.invalidated.contains(&first.ids[4]),
            "the old Buy is invalidated"
        );
    }

    /// `#app` survives the re-render by key, so a heading renamed beside
    /// the list does not invalidate the list's items: the fingerprint
    /// stops at the anchor. Without one, the renamed heading changes the
    /// root's content and nothing below it is carried.
    #[test]
    fn a_key_carried_ancestor_anchors_the_fingerprints_below_it() {
        let spec = |heading: &'static str, keys: [&'static str; 5]| {
            [
                (0, Window, "app", keys[0]),
                (1, Heading, heading, keys[1]),
                (1, List, "", keys[2]),
                (2, ListItem, "milk", keys[3]),
                (3, Button, "Delete", keys[4]),
            ]
        };
        let mut id = View::new();
        id.rebind(tree(&spec("Todo (1 left)", ["r", "", "", "", ""])))
            .unwrap();
        let r = id
            .rebind(tree(&spec("Todo (0 left)", ["r", "", "", "", ""])))
            .unwrap();
        assert_eq!(r.tiers[0], Tier::SourceKey);
        assert_eq!(r.tiers[1], Tier::Fresh, "the renamed heading");
        assert_eq!(r.tiers[2..], [Tier::Fingerprint; 3]);

        let mut id = View::new();
        id.rebind(tree(&spec("Todo (1 left)", [""; 5]))).unwrap();
        let r = id.rebind(tree(&spec("Todo (0 left)", [""; 5]))).unwrap();
        assert_eq!(
            r.tiers,
            vec![Tier::Fresh; 5],
            "no anchor: the root's content changed"
        );
    }

    /// The corpus's table case: rows that differ only in a cell's value
    /// are twins. Two survive by key, one is lost, one is appended. The
    /// survivors' anchors set their cells apart, but the lost row's cells
    /// must not bind to the appended row's cells by elimination.
    #[test]
    fn anchors_never_make_a_twin_look_unique() {
        use NodeRole::{Cell, Row, Table};
        // Each row's cell and button keys derive from the row's own key.
        let keyed = |row: &'static str| -> [&'static str; 3] {
            match row {
                "Dee" => ["Dee", "Dee.a", "Dee.b"],
                "Bob" => ["Bob", "Bob.a", "Bob.b"],
                "Cid" => ["Cid", "Cid.a", "Cid.b"],
                _ => ["Eve", "Eve.a", "Eve.b"],
            }
        };
        let rows = |names: [&'static str; 3]| {
            let mut v = vec![(0, Window, "app", "app"), (1, Table, "", "tb")];
            for name in names {
                let [row, cell, button] = keyed(name);
                v.push((2, Row, "", row));
                v.push((3, Cell, "", cell));
                v.push((4, Button, "Remove", button));
            }
            v
        };
        let mut id = View::new();
        let first = id.rebind(tree(&rows(["Dee", "Bob", "Cid"]))).unwrap();
        let r = id.rebind(tree(&rows(["Dee", "Bob", "Eve"]))).unwrap();
        assert_eq!(r.tiers[8..], [Tier::Fresh; 3], "Eve's row, cell and button");
        for gone in &first.ids[8..] {
            assert!(r.invalidated.contains(gone), "Cid's nodes are invalidated");
        }
    }

    /// Uniqueness is counted over the whole tree: a twin bound by key still
    /// makes its fingerprint ambiguous for the unbound one.
    #[test]
    fn a_twin_bound_by_key_keeps_the_other_twin_ambiguous() {
        let mut id = View::new();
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
        let mut id = View::new();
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
        assert_eq!(
            c.ids,
            vec![4, 5],
            "after a reset nothing carries, nothing repeats"
        );
        assert!(c.invalidated.is_empty());
        let all: Vec<u32> = [a.ids, b.ids, c.ids].concat();
        let mut dedup = all.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn running_out_of_ids_is_an_error_not_a_wrap() {
        let last = FIRST_ROW_ID - 1;
        let mut id = View::starting_at(last - 1);
        let spec = [(0, Window, "w", "k0"), (1, Button, "A", "k1")];
        assert_eq!(id.rebind(tree(&spec)).unwrap().ids, vec![last - 1, last]);
        // Nothing fresh needed: still fine.
        assert!(id.rebind(tree(&spec)).is_ok());
        // One fresh id needed, none left.
        let more = [
            (0, Window, "w", "k0"),
            (1, Button, "A", "k1"),
            (1, Button, "B", "k2"),
        ];
        assert_eq!(id.rebind(tree(&more)), Err(Exhausted));
    }

    #[test]
    fn the_empty_tree_invalidates_everything() {
        let mut id = View::new();
        id.rebind(tree(&[(0, Window, "w", "k0")])).unwrap();
        let r = id.rebind(Tree::default()).unwrap();
        assert!(r.ids.is_empty());
        assert_eq!(r.invalidated, vec![1]);
    }
}

/// The offline measurement P2.2.1's acceptance names: replay a corpus of
/// trees recorded from real Firefox ESR through [`Identity`] and judge every
/// carried id against ground truth the fingerprint never sees.
///
/// The corpus is `tests/fixtures/identity/CLASS/TRACE/NN.vtree`: one
/// directory per mutation class, one per trace, the trees in step order.
/// Its README says how it was recorded and what the labels are. Each tree's
/// ground truth is its nodes' `description`, `t:LABEL` naming the logical
/// element; the test strips every description before identity sees a tree.
///
/// Per consecutive pair of trees in a trace:
///
/// - a **false identification** is a node whose id was carried from an old
///   node with a different label, or with a label on one side only. The
///   acceptance: zero, over the whole corpus.
/// - a **re-identification opportunity** is a label present once in both
///   trees; it is **re-identified** when the new node holds the old node's
///   id. The rate is reported per class and pinned below, so a change to
///   the fingerprint that moves it has to move the published table too.
#[cfg(test)]
mod corpus {
    use super::testing::View;
    use super::*;
    use std::path::{Path, PathBuf};
    use vitrin_protocol::generated::vitrin_view::NodeProperty;

    fn dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/identity")
    }

    fn sorted(p: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p)
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
            .map(|e| e.unwrap().path())
            .collect();
        v.sort();
        v
    }

    /// The tree with every description removed, and each node's label.
    fn load(path: &Path) -> (Tree, Vec<Option<String>>) {
        let bytes = std::fs::read(path).unwrap();
        let mut tree = Tree::decode(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let labels = tree
            .nodes
            .values()
            .map(|n| {
                property(n, NodeProperty::Description)
                    .and_then(|d| std::str::from_utf8(d).ok())
                    .and_then(|d| d.strip_prefix("t:"))
                    .map(str::to_owned)
            })
            .collect();
        let description = NodeProperty::Description.to_wire();
        for n in tree.nodes.values_mut() {
            n.properties.remove(&description);
        }
        (tree, labels)
    }

    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    struct Tally {
        traces: usize,
        pairs: usize,
        opportunities: usize,
        by_key: usize,
        by_fingerprint: usize,
        false_ids: usize,
    }

    /// `keyless`: as a source would send them that keys `#app` and what is
    /// around it but nothing inside it, so that tier 2 has all of a
    /// re-render to decide.
    fn measure(keyless: bool) -> (BTreeMap<String, Tally>, Vec<String>) {
        let mut out = BTreeMap::new();
        let mut errors = Vec::new();
        for class in sorted(&dir()).into_iter().filter(|p| p.is_dir()) {
            let name = class.file_name().unwrap().to_string_lossy().into_owned();
            let tally: &mut Tally = out.entry(name.clone()).or_default();
            for trace in sorted(&class) {
                tally.traces += 1;
                let mut id = View::new();
                let mut prev: Option<(Vec<u32>, Vec<Option<String>>)> = None;
                for file in sorted(&trace) {
                    let (mut tree, labels) = load(&file);
                    if keyless {
                        for (n, label) in tree.nodes.values_mut().zip(&labels) {
                            if label.as_deref().is_some_and(|l| l != "app") {
                                n.properties.remove(&NodeProperty::SourceKey.to_wire());
                            }
                        }
                    }
                    let r = id.rebind(tree).unwrap();
                    if let Some((old_ids, old_labels)) = prev.take() {
                        tally.pairs += 1;
                        let old_of: HashMap<u32, usize> =
                            old_ids.iter().enumerate().map(|(o, &i)| (i, o)).collect();
                        for (i, &core) in r.ids.iter().enumerate() {
                            if r.tiers[i] == Tier::Fresh {
                                continue;
                            }
                            let o = old_of[&core];
                            if old_labels[o] != labels[i] {
                                tally.false_ids += 1;
                                errors.push(format!(
                                    "{}: {:?} carried {:?}'s id by {:?}",
                                    file.strip_prefix(dir()).unwrap().display(),
                                    labels[i],
                                    old_labels[o],
                                    r.tiers[i]
                                ));
                            }
                        }
                        let once = |ls: &[Option<String>]| {
                            let mut m: HashMap<String, Option<usize>> = HashMap::new();
                            for (i, l) in ls.iter().enumerate() {
                                if let Some(l) = l {
                                    m.entry(l.clone())
                                        .and_modify(|e| *e = None)
                                        .or_insert(Some(i));
                                }
                            }
                            m
                        };
                        let new_once = once(&labels);
                        for (label, o) in once(&old_labels) {
                            let (Some(o), Some(Some(i))) = (o, new_once.get(&label)) else {
                                continue;
                            };
                            tally.opportunities += 1;
                            if r.ids[*i] == old_ids[o] {
                                match r.tiers[*i] {
                                    Tier::SourceKey => tally.by_key += 1,
                                    Tier::Fingerprint => tally.by_fingerprint += 1,
                                    Tier::Fresh => unreachable!(),
                                }
                            }
                        }
                    }
                    prev = Some((r.ids, labels));
                }
            }
        }
        (out, errors)
    }

    #[test]
    fn the_firefox_corpus_has_zero_false_identifications() {
        let (tallies, errors) = measure(false);
        print_table(&tallies);
        assert!(
            errors.is_empty(),
            "false identifications:\n{}",
            errors.join("\n")
        );
        // The acceptance's shape: three classes, at least 20 traces.
        let classes: Vec<&str> = tallies.keys().map(String::as_str).collect();
        assert_eq!(classes, ["rerender", "sibling", "text"]);
        assert!(tallies.values().map(|t| t.traces).sum::<usize>() >= 20);
        // The published numbers (tests/fixtures/identity/README.md): a
        // change that moves one moves the table with it.
        assert_eq!(tallies["text"], published(8, 36, 285, 285, 0));
        assert_eq!(tallies["sibling"], published(8, 35, 270, 270, 0));
        assert_eq!(tallies["rerender"], published(8, 33, 332, 33, 0));
    }

    /// The same trees without the page's own source keys: tier 2's half.
    #[test]
    fn without_the_pages_source_keys_the_corpus_has_zero_false_identifications() {
        let (tallies, errors) = measure(true);
        print_table(&tallies);
        assert!(
            errors.is_empty(),
            "false identifications:\n{}",
            errors.join("\n")
        );
        assert_eq!(tallies["rerender"], published(8, 33, 332, 33, 118));
    }

    fn published(
        traces: usize,
        pairs: usize,
        opportunities: usize,
        by_key: usize,
        by_fingerprint: usize,
    ) -> Tally {
        Tally {
            traces,
            pairs,
            opportunities,
            by_key,
            by_fingerprint,
            false_ids: 0,
        }
    }

    fn print_table(tallies: &BTreeMap<String, Tally>) {
        println!("| Class | Traces | Tree pairs | Opportunities | By source key | By fingerprint | Re-identified | False identifications |");
        println!("|---|---|---|---|---|---|---|---|");
        for (class, t) in tallies {
            let hit = t.by_key + t.by_fingerprint;
            println!(
                "| {class} | {} | {} | {} | {} | {} | {hit} ({:.1}%) | {} |",
                t.traces,
                t.pairs,
                t.opportunities,
                t.by_key,
                t.by_fingerprint,
                100.0 * hit as f64 / t.opportunities.max(1) as f64,
                t.false_ids
            );
        }
    }
}
