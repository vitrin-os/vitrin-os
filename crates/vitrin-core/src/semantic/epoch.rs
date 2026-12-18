// SPDX-License-Identifier: MPL-2.0
//! The view epoch, and the tree it stamps (P2.2.3).
//!
//! **One monotonic counter per view.** D-018(5) defines the epoch over
//! (frame content + view geometry + stacking): a layout change invalidates an
//! agent's cached coordinates exactly as a repaint does, so one number must
//! move for all of them. A tree epoch beside a frame epoch would let a layout
//! move invalidate coordinates without advancing the number an agent
//! compares, so there is one [`ViewEpoch`], and every change to what the view
//! shows moves it ([`EpochCause`]):
//!
//! - **frame content**: a commit that latches new pixels
//!   ([`Scene::commit_with_damage`](crate::scene::Scene::commit_with_damage)),
//!   and a surface dropped back to the background
//!   ([`Scene::clear_surface`](crate::scene::Scene::clear_surface));
//! - **the tree**: a commit that latches a pushed tree ([`TreeSlot::latch`]);
//! - **view geometry**: the output's view size changing under the realm
//!   ([`RealmScenes::set_view_size`](crate::scene::realms::RealmScenes::set_view_size));
//! - **stacking**: the realm gaining or losing the output
//!   ([`RealmScenes::bind`](crate::scene::realms::RealmScenes::bind),
//!   [`RealmScenes::unbind`](crate::scene::realms::RealmScenes::unbind)),
//!   which is the stacking this core has. `vitrin_layout_focus.focus`
//!   reaches it through `bind`. Proving that a real client's arrangement
//!   refuses a stale actuation is P2.3.8's job, against P2.3.3's
//!   compare-and-swap.
//!
//! The counter is a view's, not a commit's. A commit that latches pixels and
//! a tree moves it twice, once for each, and a bind that moves the output
//! from one realm to another moves both realms' counters. What the counter
//! promises is order and uniqueness: it never goes back, and a value is never
//! reused within a session.
//!
//! **This replaced two clocks.** P2.1.6's tree slot counted committed trees,
//! and `RealmScene::layout_generation` counted geometry and stacking changes
//! that nothing read yet, landed beside the code that moves geometry so that
//! this module could fold it in rather than re-plumb every bind site. Both
//! are this counter now.
//!
//! # An observer cannot read a half-applied tree
//!
//! The tree and the counter live in one value, [`TreeSlot`], and that value
//! changes in exactly two ways: [`TreeSlot::latch`] moves the counter and
//! swaps in a whole payload in one `&mut self` call, and [`TreeSlot::bump`]
//! moves the counter alone. No method hands out a mutable view of a stored
//! tree, so no code can edit one in place. A reader gets a [`TreeSnapshot`]:
//! the payload and the version, read together from one `&self` borrow, which
//! the borrow checker forbids to overlap any `&mut` to the slot. So a version
//! is never paired with another tree's bytes, and no tree is half replaced
//! when it is served. That is a property of the types, not of the event
//! loop's scheduling. E2.2's later work (identity, deltas) builds the next
//! tree on the side and swaps it in here, and cannot do otherwise.
//!
//! What it does not join: a capture is served from the session's view cache,
//! refreshed at the next composite, and `frame_ready` carries no epoch on the
//! wire. Pairing a frame with the epoch it was composed at is E2.3's
//! (P2.3.x), on top of this counter.
//!
//! # Version 0, and a spent counter
//!
//! `tree_ready.version` is the view's epoch when a tree is stored, and `0`
//! when none is (IDL): a sentinel for "no tree", not a reading of the clock.
//! The clock itself survives a shim's death, so a tree pushed by the next
//! shim is served at a later version than anything served before it.
//!
//! The counter is a `u32` and is never wrapped. A view that has spent it
//! drops its tree and serves the empty tree at version `0` from then on, and
//! every later change stays unnumbered. Re-using a number would let a
//! compare-and-swap accept a stale actuation. Being stuck only makes the view
//! unobservable as a tree. What a spent view must refuse is E2.3's to
//! specify; at one change per frame at 60 Hz it is more than two years of
//! one session.

use super::delta::TreeHistory;
use super::identity::{Identity, Tier};
use super::{ReadTree, Tree, EMPTY_TREE};

/// What moved a view's epoch. Carried to the trace log only: every cause
/// moves the same counter by the same step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EpochCause {
    /// New pixels latched, or the surface dropped back to the background.
    Frame,
    /// A pushed tree latched at commit.
    Tree,
    /// The view's geometry changed: the output's size moved under it.
    Geometry,
    /// The view's stacking changed: it gained or lost the output.
    Stacking,
}

/// One view's epoch counter. `0` before anything has changed; never wraps.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewEpoch(u32);

impl ViewEpoch {
    /// The current value.
    pub fn current(self) -> u32 {
        self.0
    }

    /// Move the counter one step for `cause`. `None` once it is spent: it
    /// then stays at `u32::MAX` and is never wrapped.
    pub fn bump(&mut self, cause: EpochCause) -> Option<u32> {
        let next = self.0.checked_add(1)?;
        self.0 = next;
        tracing::trace!(?cause, epoch = next, "view epoch");
        Some(next)
    }
}

/// One view's epoch and its committed tree, changed together. Lives in the
/// realm's [`Scene`](crate::scene::Scene), beside the pixels it describes.
///
/// Beside them, the trees the view showed before ([`TreeHistory`], P2.2.4),
/// which change in the same calls: a latch retires the tree it replaces, and
/// whatever empties the slot empties the history. So the history can never
/// hold a tree the slot did not show, nor outlive the surface it described.
///
/// And the view's node identity ([`Identity`], P2.2.1): every tree is
/// rebound to core ids before it is swapped in, so the current tree, every
/// retained one and every reply built from them name nodes by core id.
#[derive(Debug, Default)]
pub(crate) struct TreeSlot {
    current: Option<Current>,
    history: TreeHistory,
    epoch: ViewEpoch,
    identity: Identity,
}

/// The stored tree, and the first version it was current at: it stays
/// current, re-stamped, until the next latch or until the slot empties.
#[derive(Debug)]
struct Current {
    tree: ReadTree,
    since: u32,
}

impl TreeSlot {
    /// Latch a committed tree: move the epoch, rebind the tree to core ids
    /// against the one it replaces, and swap it in, as one step. Returns
    /// the version it is served at, or `None` when the epoch is spent or the
    /// view has handed out every node id, in which case the slot empties
    /// rather than serving a tree under a reused number.
    ///
    /// `pushed` is in the shim's ids; what is stored, and served, is the
    /// same tree in core ids, re-encoded. A shim's ids are preorder
    /// positions that mean nothing in its next push, so they never leave
    /// the core.
    pub fn latch(&mut self, pushed: ReadTree) -> Option<u32> {
        let Some(version) = self.epoch.bump(EpochCause::Tree) else {
            self.empty();
            return None;
        };
        let prev = self.current.as_ref().map(|c| &c.tree.tree);
        let rebound = match self.identity.rebind(prev, pushed.tree) {
            Ok(rebound) => rebound,
            Err(exhausted) => {
                tracing::warn!(version, "{exhausted}: the view's tree is dropped");
                self.empty();
                return None;
            }
        };
        tracing::trace!(
            version,
            by_key = rebound
                .tiers
                .iter()
                .filter(|t| **t == Tier::SourceKey)
                .count(),
            by_fingerprint = rebound
                .tiers
                .iter()
                .filter(|t| **t == Tier::Fingerprint)
                .count(),
            fresh = rebound.tiers.iter().filter(|t| **t == Tier::Fresh).count(),
            invalidated = rebound.invalidated.len(),
            "node identity"
        );
        let tree = ReadTree {
            bytes: rebound.tree.encode().into_boxed_slice(),
            tree: rebound.tree,
        };
        if let Some(old) = self.current.replace(Current {
            tree,
            since: version,
        }) {
            // Current from its latch until the step before this one.
            self.history.retire(old.since, version - 1, old.tree.bytes);
        }
        Some(version)
    }

    /// Move the epoch for a change that is not a tree: a frame, the view's
    /// geometry, its stacking. The stored tree stays, now current at the new
    /// value. `None` when spent, and the slot empties as in [`Self::latch`].
    pub fn bump(&mut self, cause: EpochCause) -> Option<u32> {
        let moved = self.epoch.bump(cause);
        if moved.is_none() {
            self.empty();
        }
        moved
    }

    /// The view's epoch now.
    pub fn epoch(&self) -> u32 {
        self.epoch.current()
    }

    /// The shim connection is gone: its tree goes with its pixels. The epoch
    /// stays (the caller moves it for the frame change), so the next shim's
    /// first tree is served at a later version, never a reused one.
    ///
    /// The history goes too: a tree of a surface that is gone is never a
    /// delta base for the next surface's (`observe_tree`'s trigger 3). And
    /// with the tree, every node id it held: the next shim's first tree is
    /// rebound against nothing, so none of its nodes carries an id of this
    /// one's, and the id count continues, so none is reused.
    pub fn clear(&mut self) {
        self.empty();
    }

    fn empty(&mut self) {
        self.current = None;
        self.history.clear();
    }

    /// The stored tree and the first version it was current at, `None` when
    /// no tree is stored.
    pub(super) fn current(&self) -> Option<(&ReadTree, u32)> {
        self.current.as_ref().map(|c| (&c.tree, c.since))
    }

    /// The tree the view shows now, in core ids, `None` when none is stored:
    /// what a `node:` grant is judged against at a use (P2.2.6).
    pub fn tree(&self) -> Option<&Tree> {
        self.current.as_ref().map(|c| &c.tree.tree)
    }

    /// The trees the view showed before this one.
    pub(super) fn history(&self) -> &TreeHistory {
        &self.history
    }

    /// What `observe_tree` serves for this view right now: the committed
    /// tree at the view's current epoch, or the empty tree at version 0 when
    /// none is stored. Both halves come from this one borrow.
    pub fn snapshot(&self) -> TreeSnapshot<'_> {
        match &self.current {
            Some(current) => TreeSnapshot {
                bytes: &current.tree.bytes,
                version: self.epoch.current(),
            },
            None => TreeSnapshot {
                bytes: &EMPTY_TREE,
                version: 0,
            },
        }
    }
}

/// A borrowed view of one committed tree, what the chokepoint is handed
/// for an `observe_tree` exactly as it is handed a
/// [`RealmViewFrame`](crate::capture::RealmViewFrame) for a capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeSnapshot<'a> {
    pub bytes: &'a [u8],
    /// `tree_ready.version`: the view's epoch, at which this tree is
    /// current; 0 for the empty tree served when none is stored.
    pub version: u32,
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use vitrin_protocol::generated::vitrin_view::NodeRole;
    use vitrin_protocol::tree::{Node, Tree};

    use super::*;
    use crate::grants::RealmId;
    use crate::scene::realms::RealmScenes;
    use crate::scene::tests::client_pixels;
    use crate::scene::SurfaceContent;
    use crate::semantic::PendingTree;

    /// A one-node tree named `tag`, read as a push is.
    fn named(tag: &str) -> ReadTree {
        let mut node = Node {
            role: NodeRole::Button.to_wire(),
            ..Node::default()
        };
        node.properties.insert(1, tag.as_bytes().to_vec());
        let tree = Tree {
            root: 1,
            nodes: BTreeMap::from([(1, node)]),
        };
        ReadTree::read(tree.encode().into_boxed_slice()).unwrap()
    }

    #[test]
    fn every_cause_moves_the_one_counter() {
        let mut slot = TreeSlot::default();
        assert_eq!(slot.epoch(), 0);
        assert_eq!(slot.bump(EpochCause::Frame), Some(1));
        assert_eq!(slot.latch(named("a")), Some(2));
        assert_eq!(slot.bump(EpochCause::Geometry), Some(3));
        assert_eq!(slot.bump(EpochCause::Stacking), Some(4));
        assert_eq!(
            slot.snapshot(),
            TreeSnapshot {
                bytes: &named("a").bytes,
                version: 4
            },
            "a tree is served at the view's epoch, so a layout move re-stamps it"
        );
    }

    #[test]
    fn the_epoch_survives_a_cleared_slot() {
        let mut slot = TreeSlot::default();
        assert_eq!(slot.latch(named("a")), Some(1));
        assert_eq!(slot.latch(named("b")), Some(2));
        assert_eq!(slot.history().retained().0, 1, "a is retained as a base");
        slot.clear();
        assert_eq!(
            slot.history().retained(),
            (0, 0),
            "and goes with the surface"
        );
        assert_eq!(
            slot.snapshot(),
            TreeSnapshot {
                bytes: &EMPTY_TREE,
                version: 0
            },
            "a dead shim's tree is never served"
        );
        assert_eq!(
            slot.latch(named("c")),
            Some(3),
            "the next shim's first tree is a new version, never a reused one"
        );
    }

    #[test]
    fn a_spent_epoch_empties_the_slot_rather_than_wrapping() {
        let mut slot = TreeSlot {
            epoch: ViewEpoch(u32::MAX - 3),
            ..TreeSlot::default()
        };
        assert_eq!(slot.latch(named("before")), Some(u32::MAX - 2));
        assert_eq!(slot.latch(named("last")), Some(u32::MAX - 1));
        assert_eq!(slot.bump(EpochCause::Frame), Some(u32::MAX));
        assert_eq!(
            slot.snapshot().version,
            u32::MAX,
            "the last value is still served"
        );
        assert_eq!(slot.bump(EpochCause::Geometry), None);
        assert_eq!(
            slot.snapshot().bytes,
            &EMPTY_TREE,
            "spent: the tree is dropped"
        );
        assert_eq!(slot.history().retained(), (0, 0), "and every base with it");
        assert_eq!(slot.snapshot().version, 0);
        assert_eq!(slot.latch(named("over")), None);
        assert_eq!(slot.snapshot().version, 0);
        assert_eq!(slot.epoch(), u32::MAX, "and the counter never wraps");
    }

    // --- the interleaving test ---------------------------------------------

    /// SplitMix64, as `vitrin-protocol`'s delta test uses: the seed names the
    /// interleaving, so a failure is reproducible from its number.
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
            (self.next() % n as u64) as usize
        }
    }

    /// A valid tree of 1 to 12 nodes whose root is named `tag`, so a served
    /// tree says which push it was.
    fn random_tree(rng: &mut Rng, tag: u64) -> Box<[u8]> {
        let count = 1 + rng.below(12);
        let mut tree = Tree {
            root: 1,
            nodes: BTreeMap::new(),
        };
        for id in 1..=count as u32 {
            let role = [NodeRole::Button, NodeRole::Group, NodeRole::TextInput][rng.below(3)];
            let mut node = Node {
                role: role.to_wire(),
                ..Node::default()
            };
            if id == 1 {
                node.properties
                    .insert(1, format!("push {tag}").into_bytes());
            }
            // A source key per position: a node whose role the next push
            // repeats keeps its core id (P2.2.1), so consecutive trees share
            // ids and some deltas carry ops.
            node.properties.insert(
                vitrin_protocol::generated::vitrin_view::NodeProperty::SourceKey.to_wire(),
                format!("k{id}").into_bytes(),
            );
            tree.nodes.insert(id, node);
            if id > 1 {
                let parent = 1 + rng.below(id as usize - 1) as u32;
                tree.nodes.get_mut(&parent).unwrap().children.push(id);
            }
        }
        tree.encode().into_boxed_slice()
    }

    /// A tree as its ids do not matter: (depth, node without its child
    /// list) in preorder, which fixes the ordered tree it describes. The
    /// core serves a pushed tree in its own ids (P2.2.1), so what the test
    /// can hold it to is this: the same tree, renamed.
    fn shape(bytes: &[u8]) -> Vec<(usize, Node)> {
        let tree = Tree::decode(bytes).unwrap();
        let mut out = Vec::new();
        let mut stack = if tree.nodes.is_empty() {
            vec![]
        } else {
            vec![(0, tree.root)]
        };
        while let Some((depth, id)) = stack.pop() {
            let node = &tree.nodes[&id];
            stack.extend(node.children.iter().rev().map(|&c| (depth + 1, c)));
            out.push((
                depth,
                Node {
                    children: vec![],
                    ..node.clone()
                },
            ));
        }
        out
    }

    fn sealed(bytes: &[u8]) -> std::os::fd::OwnedFd {
        use std::io::Write;
        let fd =
            rustix::fs::memfd_create("epoch-test", rustix::fs::MemfdFlags::ALLOW_SEALING).unwrap();
        let mut file = std::fs::File::from(fd);
        file.write_all(bytes).unwrap();
        rustix::fs::fcntl_add_seals(
            &file,
            rustix::fs::SealFlags::SHRINK
                .union(rustix::fs::SealFlags::GROW)
                .union(rustix::fs::SealFlags::WRITE),
        )
        .unwrap();
        std::os::fd::OwnedFd::from(file)
    }

    /// What one realm's view should hold, kept by the test beside the real
    /// thing.
    #[derive(Default)]
    struct Model {
        epoch: u32,
        tree: Option<Box<[u8]>>,
        pending: PendingTree,
        serial: u32,
    }

    /// **The interleaving test** (P2.2.3's acceptance): 10 000 randomized
    /// interleavings of pushes, commits and observes over two realms, mixed
    /// with every other cause that moves an epoch (a frame alone, a bind, an
    /// unbind, a resize) and with shim death. After every step:
    ///
    /// - every observed tree is internally consistent: it passes every rule
    ///   of a `canonical_v1` payload under the strict reader, so every child
    ///   it lists exists and every node but the root has exactly one parent;
    /// - it is exactly the tree last latched on that realm, at exactly that
    ///   realm's epoch: a push not yet committed is never seen, and a version
    ///   never names two different trees;
    /// - every observer's versions are strictly non-decreasing per realm
    ///   (version 0, "no tree stored", is the IDL's sentinel and is checked
    ///   against the model instead);
    /// - every step that changes what a view shows strictly moves that view's
    ///   epoch, and a step that changes nothing moves none;
    /// - (P2.2.4) every observer that keeps the tree it was answered, and asks
    ///   again from that version, reconstructs exactly the tree the view
    ///   shows, whether the answer was a delta or a full tree, across pushes,
    ///   layout moves and shim deaths; and deltas, full trees and resyncs all
    ///   occur, so the property is not met vacuously. (Few deltas carry ops:
    ///   these trees are 1 to 12 nodes that keep an id only where a node at
    ///   the same position repeats its role, so a changed tree is mostly
    ///   cheaper whole, trigger 4. `delta.rs`'s tests take the large-tree
    ///   side.)
    #[test]
    fn ten_thousand_interleavings_of_push_and_observe() {
        use crate::semantic::{Answer, ServedVersions};
        use vitrin_protocol::tree::Delta;
        let (mut deltas, mut changes, mut fulls, mut resyncs) = (0u32, 0u32, 0u32, 0u32);
        let realms = [RealmId::new("realm-a"), RealmId::new("realm-b")];
        for seed in 0..10_000u64 {
            let mut rng = Rng(seed);
            let mut scenes = RealmScenes::new((64, 48));
            let mut models: [Model; 2] = Default::default();
            let mut bound: Option<usize> = None;
            let mut size = (64u32, 48u32);
            let mut tag = 0u64;
            // observer -> realm -> last nonzero version seen
            let mut seen: [[u32; 2]; 3] = [[0; 2]; 3];
            // (realm, version) -> the bytes served at it
            let mut named: HashMap<(usize, u32), Box<[u8]>> = HashMap::new();
            // observer -> realm -> the tree it holds, built from its answers
            let mut holds: [[Option<(u32, Tree)>; 2]; 3] = Default::default();
            let mut served: [[ServedVersions; 2]; 3] = Default::default();

            for step in 0..40 {
                let r = rng.below(2);
                let realm = &realms[r];
                let before: Vec<u32> = realms
                    .iter()
                    .map(|id| scenes.scene(id).map_or(0, |s| s.epoch()))
                    .collect();
                let mut moved = [false; 2];
                match rng.below(9) {
                    // A push: staged shim-side, latched only at the commit.
                    0 | 1 => {
                        tag += 1;
                        let tree = random_tree(&mut rng, tag);
                        let m = &mut models[r];
                        m.serial += 1;
                        m.pending
                            .stage(&sealed(&tree), tree.len() as u32, m.serial)
                            .unwrap();
                    }
                    // A commit: new pixels, then the staged tree if any,
                    // in the shim server's order.
                    2 | 3 => {
                        let scene = scenes.scene_mut(realm);
                        scene.commit(SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap());
                        let m = &mut models[r];
                        m.epoch += 1;
                        if let Some(tree) = m.pending.take() {
                            let bytes = tree.bytes.clone();
                            assert_eq!(scene.commit_tree(tree), Some(m.epoch + 1));
                            m.epoch += 1;
                            m.tree = Some(bytes);
                        }
                        moved[r] = true;
                    }
                    // Stacking: bind this realm, or unbind.
                    4 => {
                        if bound != Some(r) {
                            scenes.bind(realm);
                            if let Some(old) = bound {
                                models[old].epoch += 1;
                                moved[old] = true;
                            }
                            models[r].epoch += 1;
                            moved[r] = true;
                            bound = Some(r);
                        } else {
                            scenes.bind(realm); // the same realm again: nothing
                        }
                    }
                    5 => {
                        scenes.unbind();
                        if let Some(old) = bound.take() {
                            models[old].epoch += 1;
                            moved[old] = true;
                        }
                    }
                    // Geometry: the output resized, or not.
                    6 => {
                        let next = if rng.below(2) == 0 {
                            size
                        } else {
                            (size.0 + 8, 48)
                        };
                        scenes.set_view_size(next);
                        if next != size {
                            for (i, id) in realms.iter().enumerate() {
                                if scenes.scene(id).is_some() {
                                    models[i].epoch += 1;
                                    moved[i] = true;
                                }
                            }
                            size = next;
                        }
                    }
                    // Shim death: pixels and tree go, the epoch does not.
                    7 => {
                        if scenes.scene(realm).is_some() {
                            scenes.scene_mut(realm).clear_surface();
                            let m = &mut models[r];
                            m.epoch += 1;
                            m.tree = None;
                            m.pending = PendingTree::default();
                            m.serial = 0;
                            moved[r] = true;
                        }
                    }
                    // An observe, by one of three observers.
                    _ => {
                        let observer = rng.below(3);
                        let Some(scene) = scenes.scene(realm) else {
                            continue;
                        };
                        let snap = scene.tree();
                        let m = &models[r];
                        if snap.version == 0 {
                            assert!(m.tree.is_none(), "seed {seed} step {step}: tree lost");
                            assert_eq!(snap.bytes, &EMPTY_TREE);
                        } else {
                            assert_eq!(snap.version, m.epoch, "seed {seed} step {step}");
                            assert_eq!(
                                Some(shape(snap.bytes)),
                                m.tree.as_deref().map(shape),
                                "seed {seed} step {step}: not the tree last latched"
                            );
                            let last = &mut seen[observer][r];
                            assert!(
                                snap.version >= *last,
                                "seed {seed} step {step}: observer {observer} went back \
                                 from {last} to {}",
                                snap.version
                            );
                            *last = snap.version;
                            let earlier = named
                                .entry((r, snap.version))
                                .or_insert_with(|| snap.bytes.into());
                            assert_eq!(
                                &**earlier, snap.bytes,
                                "seed {seed} step {step}: one version, two trees"
                            );
                        }
                        let shown = match Tree::decode(snap.bytes) {
                            Ok(tree) => tree,
                            Err(err) => panic!(
                                "seed {seed} step {step}: served an inconsistent tree: {err}"
                            ),
                        };
                        // The same observer, asking the way an SDK does.
                        let held = &mut holds[observer][r];
                        let since = held.as_ref().map_or(0, |(v, _)| *v);
                        let answer = scene
                            .tree_slot()
                            .answer(since, &served[observer][r])
                            .unwrap_or_else(|a| {
                                panic!("seed {seed} step {step}: a held version is ahead: {a:?}")
                            });
                        let rebuilt = match &answer {
                            Answer::Full { bytes, .. } => {
                                fulls += 1;
                                if since != 0 {
                                    resyncs += 1;
                                }
                                Tree::decode(bytes).unwrap()
                            }
                            Answer::Delta { bytes, .. } => {
                                deltas += 1;
                                let (_, base) = held.as_ref().expect("a delta needs a base");
                                let delta = Delta::decode(bytes).unwrap();
                                if !delta.ops.is_empty() {
                                    changes += 1;
                                }
                                delta.apply(base, since).unwrap_or_else(|e| {
                                    panic!("seed {seed} step {step}: delta refused: {e:?}")
                                })
                            }
                        };
                        assert_eq!(
                            rebuilt, shown,
                            "seed {seed} step {step}: observer {observer} rebuilt another tree"
                        );
                        assert_eq!(answer.version(), snap.version, "seed {seed} step {step}");
                        served[observer][r].record(answer.version());
                        *held = (answer.version() != 0).then(|| (answer.version(), rebuilt));
                    }
                }
                for (i, id) in realms.iter().enumerate() {
                    let now = scenes.scene(id).map_or(0, |s| s.epoch());
                    assert_eq!(now, models[i].epoch, "seed {seed} step {step} realm {i}");
                    if moved[i] {
                        assert!(
                            now > before[i],
                            "seed {seed} step {step}: a change moved nothing"
                        );
                    } else {
                        assert_eq!(now, before[i], "seed {seed} step {step}: nothing moved it");
                    }
                }
            }
        }
        assert!(
            deltas > 1_000 && changes > 100 && fulls > 10_000 && resyncs > 1_000,
            "the interleavings exercise deltas ({deltas}, {changes} of them with ops), \
             full trees ({fulls}) and resyncs from a held version ({resyncs})"
        );
    }
}
