// SPDX-License-Identifier: MPL-2.0
//! Per-observer deltas (P2.2.4): which reply an `observe_tree` gets, a delta
//! against the tree the observer holds or a full tree, and the bounded
//! history that makes a delta possible.
//!
//! **Per observer, because two observers at different versions need
//! different answers**, and the core is the only party that knows both what
//! it served each of them and what the view shows now. The unit of "observer"
//! is the one the IDL names: a `vitrin_view` object. Two view objects on one
//! connection are two observers; a version served to one is not a version the
//! other holds.
//!
//! # The four resync triggers, and where each one is decided
//!
//! `vitrin_view.observe_tree` makes the triggers normative: a full tree when,
//! and only when, one of them holds, and a delta otherwise. [`TreeSlot::answer`]
//! checks them in this order and [`Resync`] names the one that fired:
//!
//! 1. `since_version` is 0 ([`Resync::NoBase`]).
//! 2. `since_version` is not a version this view object was served
//!    ([`Resync::NotServed`], from the object's [`ServedVersions`]), or the
//!    core no longer retains the tree it served at that version
//!    ([`Resync::NotRetained`], from the view's [`TreeHistory`]).
//! 3. The tree served at `since_version` describes another surface. The
//!    history is dropped with the surface ([`TreeSlot::clear`]), so a version
//!    from another surface's tree is never retained: trigger 3 is answered
//!    by trigger 2's mechanism, with the same full tree, and is reported as
//!    [`Resync::NotRetained`]. A surface's tree is also never a delta base
//!    for the empty tree a view without one serves.
//! 4. The delta has at least one op and its encoding is not smaller than the
//!    current tree's ([`Resync::NotSmaller`], the byte-level test
//!    [`vitrin_protocol::tree::delta_is_worth_sending`] owns).
//!
//! Before any of them, a `since_version` above the view's epoch is
//! [`AheadOfView`]: a version the view never had, which a client could have
//! known, so fatal `invalid_argument`. It is decided here, after admission,
//! rather than at decode: whether a number is ahead of a view's clock is a
//! fact about that view, and a holder whose grant is refused must not learn
//! one bit of it by dying or not dying.
//!
//! # The bounds, stated
//!
//! What the IDL requires the core to state, and what keeps a client from
//! growing the core by never observing:
//!
//! - **per view**, at most [`RETAINED_TREES`] past trees and at most
//!   [`RETAINED_BYTES`] of their encoded bytes, beside the current tree.
//!   Exceeding either drops the oldest, never grows; a tree larger than the
//!   whole budget is not retained at all. The retained bytes are the bytes
//!   the shim pushed, which passed the reader before it was latched, so a retained tree is
//!   decoded again only when it is a delta's base.
//! - **per view object**, the last [`SERVED_VERSIONS`] versions it was
//!   served: numbers only, never trees. A version older than that is
//!   answered as not served (trigger 2) even if its tree is still retained.
//!
//! Neither bound depends on how often, or whether, anybody observes: a view
//! retains its trees whether or not anyone asks, and dropping the oldest is
//! what a slow observer meets, as a full tree.
//!
//! # What the delta's ids mean
//!
//! A delta names nodes by the ids the stored trees carry, and
//! `apply(diff(old, new), old) == new` holds whatever those ids are, so what
//! an observer reconstructs is byte for byte the tree it would have been
//! served whole. The stored trees carry core ids (P2.2.1, [`super::identity`]):
//! a node the core still recognizes keeps its id, so a change to it is a
//! patch, and a node it does not is removed and its replacement inserted
//! under a fresh id. Which is why a delta never re-binds an agent's held
//! node: an invalidated id is a `remove`, and no later tree reissues it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use vitrin_protocol::tree::{self, Delta, Tree};

use super::epoch::TreeSlot;
use super::EMPTY_TREE;
use crate::grants::NodeSelector;

/// At most this many past trees per view are kept as delta bases.
pub(crate) const RETAINED_TREES: usize = 8;

/// At most this many bytes of past trees per view are kept as delta bases:
/// one full payload's bound (`docs/protocol/12-semantic-nodes.md`), so a view
/// keeps at most twice the bound in all, its current tree included.
pub(crate) const RETAINED_BYTES: usize = tree::MAX_PAYLOAD_BYTES;

/// The versions one view object remembers it was served.
pub(crate) const SERVED_VERSIONS: usize = 8;

/// One tree the view no longer shows, kept as a delta base: its bytes, and
/// the versions at which it was the view's tree, `first..=last`. Every
/// version in that range was the view's epoch while this tree was current,
/// so an observer served at any of them was served exactly these bytes.
#[derive(Debug)]
struct Past {
    first: u32,
    last: u32,
    bytes: Arc<[u8]>,
    nodes: usize,
}

/// One view's past trees, oldest first, within [`RETAINED_TREES`] and
/// [`RETAINED_BYTES`].
#[derive(Debug, Default)]
pub(crate) struct TreeHistory {
    past: VecDeque<Past>,
    bytes: usize,
}

impl TreeHistory {
    /// The tree that was current over `first..=last` has been replaced: keep
    /// it as a base, then drop the oldest while either bound is exceeded.
    pub fn retire(&mut self, first: u32, last: u32, bytes: Arc<[u8]>, nodes: usize) {
        self.bytes += bytes.len();
        self.past.push_back(Past {
            first,
            last,
            bytes,
            nodes,
        });
        while self.past.len() > RETAINED_TREES || self.bytes > RETAINED_BYTES {
            let Some(oldest) = self.past.pop_front() else {
                break;
            };
            self.bytes -= oldest.bytes.len();
        }
    }

    /// The surface is gone, or the view's clock is spent: nothing it showed
    /// can be a base again.
    pub fn clear(&mut self) {
        self.past.clear();
        self.bytes = 0;
    }

    /// The retained tree that was current at `version`, if any.
    fn at(&self, version: u32) -> Option<&Past> {
        self.past
            .iter()
            .find(|p| p.first <= version && version <= p.last)
    }

    /// How many past trees are retained, and their bytes.
    #[cfg(test)]
    pub fn retained(&self) -> (usize, usize) {
        (self.past.len(), self.bytes)
    }
}

/// The last [`SERVED_VERSIONS`] nonzero versions one `vitrin_view` object
/// was served. Fixed size, so an observer costs the core the same whatever
/// it does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ServedVersions {
    /// Newest at `next - 1` (mod the length); `0` is an empty slot, and is
    /// never a version a tree is served at.
    ring: [u32; SERVED_VERSIONS],
    next: usize,
}

impl ServedVersions {
    /// Remember that `version` was served. Version 0, the empty tree of a
    /// view with none stored, is not a version anything can be based on.
    pub fn record(&mut self, version: u32) {
        if version == 0 || self.ring.contains(&version) {
            return;
        }
        self.ring[self.next] = version;
        self.next = (self.next + 1) % SERVED_VERSIONS;
    }

    /// Whether `version` is one of the remembered ones.
    pub fn contains(&self, version: u32) -> bool {
        version != 0 && self.ring.contains(&version)
    }
}

/// Which resync trigger made a reply a full tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resync {
    /// Trigger 1: `since_version` is 0.
    NoBase,
    /// Trigger 2: this view object was not served `since_version`, or not
    /// recently enough to remember it.
    NotServed,
    /// Trigger 2 (and 3): the tree served at `since_version` is no longer
    /// retained, or belonged to a surface that is gone.
    NotRetained,
    /// Trigger 4: the delta is not smaller than the full tree.
    NotSmaller,
    /// Under a `node:` grant whose node other text names now: the empty tree.
    Renamed,
}

/// The answer to one `observe_tree`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer<'a> {
    /// A full tree (`tree_flags.delta` clear), borrowed from the slot.
    Full {
        bytes: &'a [u8],
        version: u32,
        why: Resync,
    },
    /// A delta (`tree_flags.delta` set): `bytes` is its `VTRD` encoding,
    /// against `base`, resulting in the tree current at `version`.
    Delta {
        bytes: Vec<u8>,
        base: u32,
        version: u32,
    },
}

impl Answer<'_> {
    /// `tree_ready.version`.
    pub fn version(&self) -> u32 {
        match self {
            Answer::Full { version, .. } | Answer::Delta { version, .. } => *version,
        }
    }
}

/// `since_version` is above the view's epoch: a version the view never had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AheadOfView {
    pub since_version: u32,
    pub epoch: u32,
}

/// Payload bytes that count as one node, so that a tree of few nodes and long
/// strings is charged for its strings. The two payload bounds divided: a tree
/// at either one costs the same.
pub(super) const BYTES_PER_NODE: usize = tree::MAX_PAYLOAD_BYTES / tree::MAX_NODES;

fn cost(nodes: usize, bytes: usize) -> usize {
    nodes.max(bytes / BYTES_PER_NODE)
}

/// Nodes one grant's `observe_tree`s may have the event loop walk per second,
/// sustained.
///
/// A delta is worked out on the event loop, which everybody shares, from two
/// whole trees. `max_event_rate` counts requests, and one against a tree at
/// the node bound costs what hundreds against a small one do: 0.3 s, measured
/// in a release build with every other node changed, against 4 ms at 2 000
/// nodes. This is one such answer a second, and 32 a second for an app of
/// 2 000 nodes that changes between any two: more than the default ceiling
/// asks for.
pub(crate) const WALKED_PER_SECOND: u32 = 2 * tree::MAX_NODES as u32;

/// How far ahead of [`WALKED_PER_SECOND`] a grant may run.
const LENT: Duration = Duration::from_millis(500);

/// What a grant's `observe_tree`s have cost the event loop.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct WalkBudget {
    /// When everything charged so far will have been paid for.
    paid_at: Option<Instant>,
}

impl WalkBudget {
    /// Whether another answer may be worked out at `now`, or in how many
    /// milliseconds it may, never zero. Asked before the work, which is
    /// charged after it, once its cost is known.
    pub fn check(&self, now: Instant) -> Result<(), u32> {
        let owed = self.owed(now);
        if owed < LENT {
            return Ok(());
        }
        Err((owed - LENT).as_millis() as u32 + 1)
    }

    /// How long until everything charged so far is paid for.
    pub fn owed(&self, now: Instant) -> Duration {
        self.paid_at
            .map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
    }

    pub fn charge(&mut self, walked: usize, now: Instant) {
        let paid_at = self.paid_at.map_or(now, |at| at.max(now));
        let time = Duration::from_secs(1) * walked as u32 / WALKED_PER_SECOND;
        self.paid_at = Some(paid_at + time);
    }
}

impl TreeSlot {
    /// What [`Self::answer`] costs beyond copying it out, in nodes: both trees
    /// when there is a base to compare with, and nothing otherwise.
    pub fn diff_cost(&self, since_version: u32, served: &ServedVersions) -> usize {
        match (self.current(), self.history().at(since_version)) {
            (Some((current, _)), Some(base)) if served.contains(since_version) => {
                cost(base.nodes, base.bytes.len())
                    + cost(current.tree.nodes.len(), current.bytes.len())
            }
            _ => 0,
        }
    }

    /// The answer to an `observe_tree(since_version)` from a view object that
    /// was served `served`. Reads the slot and nothing else: the caller
    /// records the answer's version in `served` once it is on the wire.
    pub fn answer(
        &self,
        since_version: u32,
        served: &ServedVersions,
    ) -> Result<Answer<'_>, AheadOfView> {
        let epoch = self.epoch();
        if since_version > epoch {
            return Err(AheadOfView {
                since_version,
                epoch,
            });
        }
        let full = |why| {
            let snapshot = self.snapshot();
            Answer::Full {
                bytes: snapshot.bytes,
                version: snapshot.version,
                why,
            }
        };
        if since_version == 0 {
            return Ok(full(Resync::NoBase));
        }
        if !served.contains(since_version) {
            return Ok(full(Resync::NotServed));
        }
        let Some((current, current_since)) = self.current() else {
            // No tree stored: the empty tree at version 0, which no delta
            // can reach (a delta's version is at least its base, never 0).
            // The history went with the tree, so this is trigger 2/3.
            return Ok(Answer::Full {
                bytes: &EMPTY_TREE,
                version: 0,
                why: Resync::NotRetained,
            });
        };
        if since_version >= current_since {
            // The observer holds the tree the view shows now, at an earlier
            // stamp of it or at this one: nothing changed in the tree. The
            // empty delta, never a full tree, and it moves the observer to
            // the current version.
            let delta = Delta {
                base_version: since_version,
                version: epoch,
                root: current.tree.root,
                ops: Vec::new(),
            };
            return Ok(Answer::Delta {
                bytes: delta.encode(),
                base: since_version,
                version: epoch,
            });
        }
        let Some(base) = self.history().at(since_version) else {
            return Ok(full(Resync::NotRetained));
        };
        // A retained tree passed the reader when it was pushed, so this
        // cannot fail; if it did, the base is as good as not retained, and
        // the observer gets the full tree rather than a guess.
        let base = match Tree::decode(&base.bytes) {
            Ok(tree) => tree,
            Err(err) => {
                tracing::error!(%err, since_version, "a retained tree no longer reads; resyncing");
                return Ok(full(Resync::NotRetained));
            }
        };
        let delta = tree::diff(&base, &current.tree, since_version, epoch);
        let bytes = delta.encode();
        if !tree::delta_is_worth_sending(bytes.len(), current.bytes.len(), delta.ops.len()) {
            return Ok(full(Resync::NotSmaller));
        }
        Ok(Answer::Delta {
            bytes,
            base: since_version,
            version: epoch,
        })
    }
}

/// A `node:` grant's view of a tree (P2.2.6): the subtree rooted at `node`,
/// its records unchanged, or the empty tree when `node` is not in `tree`.
/// Well-formed by construction: the subtree of a well-formed tree has one
/// root, every other node a child exactly once, all of it reachable.
pub(crate) fn scoped(tree: &Tree, node: NodeSelector) -> Tree {
    let ids = node.subtree(tree);
    if ids.is_empty() {
        return Tree::empty();
    }
    Tree {
        root: node.id(),
        nodes: ids
            .into_iter()
            .map(|id| (id, tree.nodes[&id].clone()))
            .collect(),
    }
}

/// The answer to one `observe_tree` under a `node:` grant: always owned,
/// because the bytes are a subtree's encoding and never the stored ones.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ScopedAnswer {
    /// What it cost, as [`TreeSlot::diff_cost`] counts: every tree decoded,
    /// cut to the subtree or compared.
    pub walked: usize,
    /// A `VTRE` full tree when `base` is `None`, a `VTRD` delta otherwise.
    pub bytes: Vec<u8>,
    pub base: Option<u32>,
    pub version: u32,
    /// The resync trigger, for a full tree.
    pub why: Option<Resync>,
}

impl TreeSlot {
    /// The answer to an observer whose `node:` grant covers nothing now
    /// because other text names its node: the empty tree at the view's
    /// version, whole, as for a node that is gone.
    pub fn answer_renamed(&self, since_version: u32) -> Result<ScopedAnswer, AheadOfView> {
        let epoch = self.epoch();
        if since_version > epoch {
            return Err(AheadOfView {
                since_version,
                epoch,
            });
        }
        Ok(ScopedAnswer {
            bytes: EMPTY_TREE.to_vec(),
            base: None,
            version: epoch,
            why: Some(Resync::Renamed),
            walked: 0,
        })
    }

    /// [`Self::answer`], for an observer whose grant names `node`: the same
    /// triggers in the same order, over the subtree of every tree instead of
    /// the tree. A delta is the difference between the subtree the observer
    /// holds and the subtree now, so what it reconstructs is exactly what a
    /// full answer would have served, and nothing outside the subtree is in
    /// either. When `node` is no longer in the view's tree, the subtree is
    /// the empty tree at the view's version: an agent holding references
    /// into it is told they are gone, and is shown nothing in their place.
    pub fn answer_scoped(
        &self,
        since_version: u32,
        served: &ServedVersions,
        node: NodeSelector,
    ) -> Result<ScopedAnswer, AheadOfView> {
        let epoch = self.epoch();
        if since_version > epoch {
            return Err(AheadOfView {
                since_version,
                epoch,
            });
        }
        // The same full answer `answer` serves, over the subtree: the
        // scoped current tree at the view's version, or the empty tree at 0
        // when the view holds none.
        let full = |why| match self.current() {
            Some((current, _)) => {
                let now = scoped(&current.tree, node);
                let bytes = now.encode();
                ScopedAnswer {
                    walked: cost(now.nodes.len(), bytes.len()),
                    bytes,
                    base: None,
                    version: epoch,
                    why: Some(why),
                }
            }
            None => ScopedAnswer {
                walked: 0,
                bytes: EMPTY_TREE.to_vec(),
                base: None,
                version: 0,
                why: Some(why),
            },
        };
        if since_version == 0 {
            return Ok(full(Resync::NoBase));
        }
        if !served.contains(since_version) {
            return Ok(full(Resync::NotServed));
        }
        let Some((current, current_since)) = self.current() else {
            return Ok(full(Resync::NotRetained));
        };
        let now = scoped(&current.tree, node);
        if since_version >= current_since {
            let delta = Delta {
                base_version: since_version,
                version: epoch,
                root: now.root,
                ops: Vec::new(),
            };
            return Ok(ScopedAnswer {
                walked: now.nodes.len(),
                bytes: delta.encode(),
                base: Some(since_version),
                version: epoch,
                why: None,
            });
        }
        let Some(base) = self.history().at(since_version) else {
            return Ok(full(Resync::NotRetained));
        };
        let base_cost = cost(base.nodes, base.bytes.len());
        let base = match Tree::decode(&base.bytes) {
            Ok(tree) => scoped(&tree, node),
            Err(err) => {
                tracing::error!(%err, since_version, "a retained tree no longer reads; resyncing");
                return Ok(full(Resync::NotRetained));
            }
        };
        let delta = tree::diff(&base, &now, since_version, epoch);
        let bytes = delta.encode();
        let full_len = now.encode().len();
        let walked = base_cost + cost(now.nodes.len(), full_len);
        if !tree::delta_is_worth_sending(bytes.len(), full_len, delta.ops.len()) {
            return Ok(ScopedAnswer {
                walked,
                ..full(Resync::NotSmaller)
            });
        }
        Ok(ScopedAnswer {
            walked,
            bytes,
            base: Some(since_version),
            version: epoch,
            why: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use vitrin_protocol::generated::vitrin_view::NodeRole;
    use vitrin_protocol::tree::Node;

    use super::*;
    use crate::semantic::{EpochCause, ReadTree};

    /// A tree of `n` buttons under a group, each named `label-i`, so two
    /// labels give two trees that differ in every name. Every node carries
    /// a source key that names its position and not its label, as a
    /// toolkit's object does across a rename: the core then keeps every id
    /// (P2.2.1), and the core ids equal the payload ids.
    fn buttons(n: u32, label: &str) -> Tree {
        let mut nodes = BTreeMap::new();
        let mut group = Node {
            role: NodeRole::Group.to_wire(),
            children: (2..2 + n).collect(),
            ..Node::default()
        };
        group.properties.insert(KEY, b"group".to_vec());
        nodes.insert(1, group);
        for id in 2..2 + n {
            let mut node = Node {
                role: NodeRole::Button.to_wire(),
                ..Node::default()
            };
            node.properties
                .insert(1, format!("{label}-{id}").into_bytes());
            node.properties.insert(KEY, format!("k{id}").into_bytes());
            nodes.insert(id, node);
        }
        Tree { root: 1, nodes }
    }

    const KEY: u32 = vitrin_protocol::generated::vitrin_view::NodeProperty::SourceKey as u32;

    /// The tree the view stores now, in core ids.
    fn current(slot: &TreeSlot) -> Tree {
        Tree::decode(slot.snapshot().bytes).unwrap()
    }

    fn read(tree: &Tree) -> ReadTree {
        ReadTree::read(tree.encode().into_boxed_slice()).unwrap()
    }

    /// Serve the way the chokepoint does: answer, then remember the version.
    fn observe<'a>(slot: &'a TreeSlot, since: u32, served: &mut ServedVersions) -> Answer<'a> {
        let answer = slot.answer(since, served).unwrap();
        served.record(answer.version());
        answer
    }

    /// What a client holds after reading `answer` on top of `held`.
    fn reconstruct(held: Option<(&Tree, u32)>, answer: &Answer<'_>) -> Tree {
        match answer {
            Answer::Full { bytes, .. } => Tree::decode(bytes).unwrap(),
            Answer::Delta { bytes, .. } => {
                let (tree, version) = held.expect("a delta needs a held tree");
                Delta::decode(bytes).unwrap().apply(tree, version).unwrap()
            }
        }
    }

    // --- `node:` grants (P2.2.6) ---------------------------------------------

    fn node(id: u32) -> NodeSelector {
        NodeSelector::parse(&format!("node:{id}")).unwrap()
    }

    /// Serve a scoped answer the way the chokepoint does, and read it on top
    /// of what the observer holds.
    fn observe_scoped(
        slot: &TreeSlot,
        held: Option<(&Tree, u32)>,
        served: &mut ServedVersions,
        granted: NodeSelector,
    ) -> (Tree, ScopedAnswer) {
        let since = held.map_or(0, |(_, v)| v);
        let answer = slot.answer_scoped(since, served, granted).unwrap();
        served.record(answer.version);
        let tree = match answer.base {
            None => Tree::decode(&answer.bytes).unwrap(),
            Some(_) => {
                let (tree, version) = held.unwrap();
                Delta::decode(&answer.bytes)
                    .unwrap()
                    .apply(tree, version)
                    .unwrap()
            }
        };
        (tree, answer)
    }

    /// A root (1) holding a panel (2) of six buttons (3-8) and one button
    /// beside the panel (9). Buttons 3 and 9 are labelled `changed`; the
    /// rest keep their labels.
    fn panel(changed: &str) -> Tree {
        let keyed = |role: NodeRole, key: &str, name: Option<String>, children: Vec<u32>| {
            let mut node = Node {
                role: role.to_wire(),
                children,
                ..Node::default()
            };
            node.properties.insert(KEY, key.as_bytes().to_vec());
            if let Some(name) = name {
                node.properties.insert(1, name.into_bytes());
            }
            node
        };
        let label = |id: u32| match id {
            3 | 9 => format!("{changed}-{id}"),
            _ => format!("fixed-{id}"),
        };
        let mut nodes = BTreeMap::new();
        nodes.insert(1, keyed(NodeRole::Group, "root", None, vec![2, 9]));
        nodes.insert(2, keyed(NodeRole::Group, "panel", None, (3..=8).collect()));
        for id in (3..=8).chain([9]) {
            nodes.insert(
                id,
                keyed(NodeRole::Button, &format!("k{id}"), Some(label(id)), vec![]),
            );
        }
        Tree { root: 1, nodes }
    }

    /// **A `node:` observer is served its subtree and nothing else, whole or
    /// as a delta**: every answer reconstructs to exactly `scoped(current)`,
    /// and a change outside the subtree is in none of them.
    #[test]
    fn a_node_observer_holds_exactly_its_subtree_through_full_trees_and_deltas() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        slot.latch(read(&panel("v0"))).unwrap();
        let granted = node(2);
        let (held, first) = observe_scoped(&slot, None, &mut served, granted);
        assert_eq!(first.base, None);
        assert_eq!(held, scoped(&current(&slot), granted));
        assert_eq!(held.root, 2);
        assert_eq!(
            held.nodes.keys().copied().collect::<Vec<_>>(),
            (2..=8).collect::<Vec<_>>()
        );

        // Buttons 3 (inside) and 9 (outside) are renamed: the delta carries
        // the one inside and nothing of the one outside.
        slot.latch(read(&panel("v1"))).unwrap();
        let (next, answer) =
            observe_scoped(&slot, Some((&held, first.version)), &mut served, granted);
        assert_eq!(answer.base, Some(first.version), "a delta, not a resync");
        assert_eq!(next, scoped(&current(&slot), granted));
        assert!(!next.nodes.contains_key(&9) && !next.nodes.contains_key(&1));
        let ops = Delta::decode(&answer.bytes).unwrap().ops;
        assert_eq!(ops.len(), 1, "one node of the subtree changed: {ops:?}");

        // Nothing changed: the empty delta, moving the observer on.
        slot.bump(EpochCause::Geometry);
        let (same, answer) =
            observe_scoped(&slot, Some((&next, answer.version)), &mut served, granted);
        assert_eq!(same, next);
        assert!(Delta::decode(&answer.bytes).unwrap().ops.is_empty());
    }

    /// **A node that is gone covers nothing**: the next answer is the empty
    /// tree, so references into it die, and none of what replaced it is
    /// served in its place.
    #[test]
    fn a_node_observer_whose_node_is_gone_is_served_the_empty_tree() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        slot.latch(read(&buttons(4, "v0"))).unwrap();
        let granted = node(5);
        let (held, first) = observe_scoped(&slot, None, &mut served, granted);
        assert_eq!(held.nodes.len(), 1);

        // Two buttons: node 5 is not in the view's tree any more.
        slot.latch(read(&buttons(2, "v0"))).unwrap();
        assert!(!current(&slot).nodes.contains_key(&5));
        let (now, _) = observe_scoped(&slot, Some((&held, first.version)), &mut served, granted);
        assert_eq!(now, Tree::empty());
        let (fresh, answer) = observe_scoped(&slot, None, &mut served, granted);
        assert_eq!(fresh, Tree::empty());
        assert_eq!(answer.version, slot.epoch(), "at the view's version, not 0");

        // No tree at all: the empty tree at 0, as unscoped.
        let empty = TreeSlot::default();
        let (none, answer) = observe_scoped(&empty, None, &mut ServedVersions::default(), granted);
        assert_eq!((none, answer.version), (Tree::empty(), 0));
    }

    // --- what an answer costs the event loop -----------------------------------

    /// The largest comparison is admitted at once and then once a second; an
    /// ordinary app's, at the default ceiling, never waits.
    #[test]
    fn comparing_the_largest_trees_is_paced_and_ordinary_ones_are_not() {
        let start = Instant::now();
        let largest = 2 * tree::MAX_NODES;
        let mut budget = WalkBudget::default();
        assert_eq!(budget.check(start), Ok(()));
        budget.charge(largest, start);
        assert_eq!(budget.check(start), Err(501));
        let next = start + Duration::from_millis(501);
        assert_eq!(budget.check(next), Ok(()));
        budget.charge(largest, next);
        assert_eq!(budget.check(next), Err(1000));
        assert_eq!(budget.check(next + Duration::from_secs(1)), Ok(()));

        let mut budget = WalkBudget::default();
        for ask in 0..200 {
            let now = start + Duration::from_millis(50) * ask;
            assert_eq!(budget.check(now), Ok(()), "ask {ask}");
            budget.charge(2 * 3_000, now);
        }
    }

    /// Only an answer that walks trees costs anything, and a `node:` grant's
    /// costs its subtree, plus the whole base when there is one to cut.
    #[test]
    fn an_answer_costs_the_trees_it_walks() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        let first = slot.latch(read(&buttons(40, "a"))).unwrap();
        let before = slot.tree().unwrap().nodes.len();
        assert_eq!(slot.diff_cost(0, &served), 0, "a full tree is copied");
        served.record(first);
        assert_eq!(slot.diff_cost(first, &served), 0, "nothing changed");
        slot.latch(read(&buttons(30, "b"))).unwrap();
        let now = slot.tree().unwrap().nodes.len();
        assert_eq!(slot.diff_cost(first, &served), before + now);
        let unserved = ServedVersions::default();
        assert_eq!(slot.diff_cost(first, &unserved), 0, "a full tree again");

        let root = NodeSelector::parse(&format!("node:{}", slot.tree().unwrap().root)).unwrap();
        let scoped = |since| slot.answer_scoped(since, &served, root).unwrap().walked;
        assert_eq!((scoped(0), scoped(first)), (now, before + now));
    }

    // --- the plan's three unit tests (P2.2.4) --------------------------------

    /// **Acceptance:** a `since_version` older than the retained window
    /// returns a full tree, flag clear, and says it was trigger 2.
    #[test]
    fn a_since_version_older_than_the_retained_window_returns_a_full_tree() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        let first = slot.latch(read(&buttons(3, "v0"))).unwrap();
        assert!(matches!(
            observe(&slot, 0, &mut served),
            Answer::Full { .. }
        ));
        // RETAINED_TREES more trees fill the window behind it, and one more
        // pushes it out.
        for i in 1..=RETAINED_TREES + 1 {
            slot.latch(read(&buttons(3, &format!("v{i}")))).unwrap();
        }
        assert_eq!(slot.history().retained().0, RETAINED_TREES);
        assert!(served.contains(first), "the object was served it");
        match slot.answer(first, &served).unwrap() {
            Answer::Full {
                bytes,
                version,
                why,
            } => {
                assert_eq!(why, Resync::NotRetained);
                assert_eq!(version, slot.epoch());
                assert_eq!(bytes, slot.snapshot().bytes);
            }
            other => panic!("expected a full tree, got {other:?}"),
        }
        // One tree later, the version just inside the window still deltas.
        let mut served = ServedVersions::default();
        let held = slot.snapshot().version;
        served.record(held);
        slot.latch(read(&buttons(4, "v-last"))).unwrap();
        assert!(matches!(
            slot.answer(held, &served).unwrap(),
            Answer::Delta { .. }
        ));
    }

    /// **Acceptance:** `since_version` equal to the current version returns
    /// the empty delta, not a full tree.
    #[test]
    fn since_version_equal_to_current_returns_the_empty_delta() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        slot.latch(read(&buttons(40, "big"))).unwrap();
        let held = observe(&slot, 0, &mut served).version();
        assert_eq!(held, slot.epoch());
        let answer = slot.answer(held, &served).unwrap();
        let Answer::Delta {
            bytes,
            base,
            version,
        } = &answer
        else {
            panic!("expected the empty delta, got {answer:?}");
        };
        assert_eq!((*base, *version), (held, held));
        let delta = Delta::decode(bytes).unwrap();
        assert!(delta.ops.is_empty());
        assert_eq!(
            bytes.len(),
            tree::DELTA_HEADER_BYTES,
            "the header and nothing else"
        );
    }

    /// **Acceptance:** a `since_version` from the future is refused, for the
    /// caller to close the connection `invalid_argument`; one equal to the
    /// epoch is not, whether or not a tree is stored.
    #[test]
    fn a_since_version_from_the_future_is_ahead_of_the_view() {
        let mut slot = TreeSlot::default();
        let served = ServedVersions::default();
        assert_eq!(
            slot.answer(1, &served),
            Err(AheadOfView {
                since_version: 1,
                epoch: 0
            }),
            "a view that never changed has had no version but 0"
        );
        slot.latch(read(&buttons(1, "a"))).unwrap();
        slot.bump(EpochCause::Frame).unwrap();
        let epoch = slot.epoch();
        assert_eq!(
            slot.answer(epoch + 1, &served),
            Err(AheadOfView {
                since_version: epoch + 1,
                epoch
            })
        );
        assert_eq!(
            slot.answer(u32::MAX, &served),
            Err(AheadOfView {
                since_version: u32::MAX,
                epoch
            })
        );
        assert!(slot.answer(epoch, &served).is_ok());
        slot.clear();
        assert!(
            slot.answer(epoch, &served).is_ok(),
            "measured against the clock, not against the empty tree's version 0"
        );
    }

    // --- the triggers one by one ---------------------------------------------

    #[test]
    fn a_delta_carries_the_observer_to_exactly_the_current_tree() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        let old = buttons(30, "same");
        slot.latch(read(&old)).unwrap();
        let first = observe(&slot, 0, &mut served);
        let held = first.version();
        let old = reconstruct(None, &first);
        // One button renamed, one added: a small change to a large tree.
        let mut new = old.clone();
        new.nodes
            .get_mut(&5)
            .unwrap()
            .properties
            .insert(1, b"renamed".to_vec());
        new.nodes.insert(
            40,
            Node {
                role: NodeRole::Button.to_wire(),
                ..Node::default()
            },
        );
        new.nodes.get_mut(&1).unwrap().children.push(40);
        slot.latch(read(&new)).unwrap();
        // The keyless new button is a fresh core id, the next one free.
        let new = current(&slot);
        assert_eq!(new.nodes[&1].children.last(), Some(&32));
        slot.bump(EpochCause::Geometry).unwrap();
        let answer = observe(&slot, held, &mut served);
        let Answer::Delta {
            bytes,
            base,
            version,
        } = &answer
        else {
            panic!("expected a delta, got {answer:?}");
        };
        assert_eq!((*base, *version), (held, slot.epoch()));
        assert!(bytes.len() < slot.snapshot().bytes.len());
        assert_eq!(reconstruct(Some((&old, held)), &answer), new);
        assert!(served.contains(*version), "the new version is remembered");
    }

    #[test]
    fn a_re_stamped_tree_is_the_empty_delta_from_any_of_its_stamps() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        slot.latch(read(&buttons(2, "a"))).unwrap();
        let held = observe(&slot, 0, &mut served).version();
        // Frames and a layout move re-stamp the same tree.
        slot.bump(EpochCause::Frame).unwrap();
        slot.bump(EpochCause::Stacking).unwrap();
        let answer = slot.answer(held, &served).unwrap();
        let Answer::Delta {
            bytes,
            base,
            version,
        } = answer
        else {
            panic!("expected the empty delta, got {answer:?}");
        };
        assert_eq!((base, version), (held, slot.epoch()));
        assert!(Delta::decode(&bytes).unwrap().ops.is_empty());
    }

    #[test]
    fn a_version_this_object_was_not_served_is_a_full_tree() {
        let mut slot = TreeSlot::default();
        let mut a = ServedVersions::default();
        let b = ServedVersions::default();
        slot.latch(read(&buttons(5, "x"))).unwrap();
        let held = observe(&slot, 0, &mut a).version();
        slot.latch(read(&buttons(5, "y"))).unwrap();
        assert!(matches!(
            slot.answer(held, &a).unwrap(),
            Answer::Delta { .. }
        ));
        assert!(
            matches!(
                slot.answer(held, &b).unwrap(),
                Answer::Full {
                    why: Resync::NotServed,
                    ..
                }
            ),
            "another view object holds that version; this one does not"
        );
        // A version the view had but nobody was served: the same.
        slot.bump(EpochCause::Frame).unwrap();
        let unserved = slot.epoch();
        slot.latch(read(&buttons(5, "z"))).unwrap();
        assert!(matches!(
            slot.answer(unserved, &a).unwrap(),
            Answer::Full {
                why: Resync::NotServed,
                ..
            }
        ));
    }

    #[test]
    fn another_surfaces_tree_is_never_a_base() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        slot.latch(read(&buttons(5, "old surface"))).unwrap();
        let held = observe(&slot, 0, &mut served).version();
        // The shim dies: its tree goes, and the history with it.
        slot.clear();
        slot.bump(EpochCause::Frame).unwrap();
        assert_eq!(slot.history().retained(), (0, 0));
        assert_eq!(
            slot.answer(held, &served).unwrap(),
            Answer::Full {
                bytes: &EMPTY_TREE,
                version: 0,
                why: Resync::NotRetained
            },
            "no tree stored: the empty tree, never a delta to version 0"
        );
        // The next shim's first tree: a full tree for the old observer.
        slot.latch(read(&buttons(5, "old surface"))).unwrap();
        assert!(matches!(
            slot.answer(held, &served).unwrap(),
            Answer::Full {
                why: Resync::NotRetained,
                ..
            }
        ));
    }

    #[test]
    fn a_delta_not_smaller_than_the_tree_is_a_full_tree() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        slot.latch(read(&buttons(3, "before"))).unwrap();
        let held = observe(&slot, 0, &mut served).version();
        // Every name changes and the tree is tiny: the patches cost more
        // than the records.
        let replaced = Tree {
            root: 100,
            nodes: BTreeMap::from([(
                100,
                Node {
                    role: NodeRole::Button.to_wire(),
                    ..Node::default()
                },
            )]),
        };
        slot.latch(read(&replaced)).unwrap();
        match slot.answer(held, &served).unwrap() {
            Answer::Full { bytes, why, .. } => {
                assert_eq!(why, Resync::NotSmaller);
                let shown = Tree::decode(bytes).unwrap();
                assert_eq!(shown, current(&slot));
                assert_eq!(
                    shown.nodes.values().collect::<Vec<_>>(),
                    replaced.nodes.values().collect::<Vec<_>>(),
                    "the pushed tree, in a fresh core id"
                );
            }
            other => panic!("expected a full tree, got {other:?}"),
        }
    }

    // --- the bounds -----------------------------------------------------------

    #[test]
    fn the_history_never_exceeds_its_count_or_its_bytes() {
        let mut history = TreeHistory::default();
        for v in 1..=3 * RETAINED_TREES as u32 {
            history.retire(v, v, vec![0u8; 10].into(), 1);
            assert!(history.retained().0 <= RETAINED_TREES);
        }
        assert_eq!(history.retained(), (RETAINED_TREES, 10 * RETAINED_TREES));
        let oldest_kept = 2 * RETAINED_TREES as u32 + 1;
        assert!(history.at(oldest_kept).is_some());
        assert!(
            history.at(oldest_kept - 1).is_none(),
            "the oldest went first"
        );

        // Bytes: two half-budget trees and a third push the first out.
        let half = RETAINED_BYTES / 2;
        let mut history = TreeHistory::default();
        history.retire(1, 1, vec![0u8; half].into(), 1);
        history.retire(2, 2, vec![0u8; half].into(), 1);
        assert_eq!(history.retained(), (2, RETAINED_BYTES));
        history.retire(3, 3, vec![0u8; 1].into(), 1);
        assert_eq!(history.retained(), (2, half + 1));
        assert!(history.at(1).is_none());

        // A tree over the whole budget is not retained at all.
        history.retire(4, 4, vec![0u8; RETAINED_BYTES + 1].into(), 1);
        assert_eq!(history.retained(), (0, 0));
    }

    #[test]
    fn an_object_remembers_its_last_versions_and_nothing_else() {
        let mut served = ServedVersions::default();
        served.record(0);
        assert!(!served.contains(0));
        for v in 1..=SERVED_VERSIONS as u32 + 3 {
            served.record(v);
        }
        assert!(!served.contains(3), "older than the last {SERVED_VERSIONS}");
        assert!(served.contains(4));
        assert!(served.contains(SERVED_VERSIONS as u32 + 3));
        // A version served twice takes one slot.
        served.record(SERVED_VERSIONS as u32 + 3);
        assert!(served.contains(4));
    }

    /// The stamps a past tree was current at all resolve to it.
    #[test]
    fn every_stamp_of_a_past_tree_is_a_base() {
        let mut slot = TreeSlot::default();
        let a = buttons(20, "a");
        let first = slot.latch(read(&a)).unwrap();
        slot.bump(EpochCause::Frame).unwrap();
        let last = slot.bump(EpochCause::Geometry).unwrap();
        let mut b = a.clone();
        b.nodes
            .get_mut(&3)
            .unwrap()
            .properties
            .insert(1, b"b".to_vec());
        slot.latch(read(&b)).unwrap();
        for held in first..=last {
            let mut served = ServedVersions::default();
            served.record(held);
            let answer = slot.answer(held, &served).unwrap();
            assert!(matches!(answer, Answer::Delta { .. }), "stamp {held}");
            assert_eq!(reconstruct(Some((&a, held)), &answer), b);
        }
    }
}
