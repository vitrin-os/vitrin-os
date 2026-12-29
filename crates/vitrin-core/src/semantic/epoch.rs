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
//! - **the tree**: a commit that latches a pushed tree ([`TreeSlot::finish`]);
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
//! changes in exactly two ways: [`TreeSlot::finish`] moves the counter and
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
//! # A latch in two halves (GHSA-xw4h-mw8h-qx9r)
//!
//! What a tree costs grows with the tree, whose size is the shim's to choose,
//! so nothing of that cost is paid on the event loop. [`LatchBase::prepare`]
//! does all of it, on the connection's worker thread ([`super::worker`]),
//! against a shared, immutable reading of the tree the view shows.
//! [`TreeSlot::finish`] is the other half: one step of the counter and one
//! swap, however large the tree. The version is not known until then, because
//! a layout change may move the counter meanwhile, so whatever `prepare`
//! computes that names it is written as "this tree's own latch"
//! ([`At::Latch`]) and read against the version the tree got.
//!
//! Freeing a tree costs as much as building one, so that leaves the loop too
//! (`Drop for Current`).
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
//!
//! # Per-node epochs (P2.3.1)
//!
//! A node's epoch is the view epoch at which that node last changed in a way
//! that should make an action aimed at it stale. It is a reading of the one
//! counter above, kept per node, and never a second clock: a node's epoch is
//! always a value the view's epoch has taken. A compare-and-swap (P2.3.3)
//! compares an action's `expected_epoch` with it.
//!
//! What moves it is PRD Doc 2 §7's list, and one class a measurement added.
//! That is Q1's v0 posture: Q1 is the open question of how coarse node
//! invalidation may be before it wrongly refuses good actions or admits
//! stale ones. The plan says to start from the list and tune it by
//! measurement (P2.3.7). **Target-invalidating** ([`Invalidation`]):
//!
//! 1. the node's **geometry** (its bounds);
//! 2. its **role**;
//! 3. its **enabled or visible state**: the `disabled` and `hidden` states;
//! 4. its **text content, when it is a text target**: the text of a node
//!    whose role takes typed text ([`is_text_target`]), in its `value` or,
//!    past the 4,096 bytes one holds, in its `text_run` children
//!    ([`super::runs`]). An edit in any run is an edit of the target;
//! 5. its **removal or reparenting**. A removed node has no epoch at all
//!    ([`TreeSlot::node_epoch`] is `None`), so every expected epoch fails
//!    against it. A node identity could not carry is removed in the same
//!    way and its replacement inserted under a fresh id, which starts at
//!    the version that inserted it;
//! 6. **what names it** ([`super::naming`]): its own name, its ancestors'
//!    names and headings, and the text of the row, list item or dialog it is
//!    in. This one is not in PRD Doc 2 §7. Without it a list that draws
//!    another row into the same toolkit objects kept its buttons' ids and
//!    epochs, and on real Firefox a click aimed at the Delete of one row was
//!    performed on another's (GHSA-xrf2-jw24-f5hh).
//!
//! **Non-invalidating**: an unrelated sibling's update, a cosmetic repaint (a
//! frame with no tree change), and the animation of another node. None of
//! them touches the target's own record, its parent or what names it, so
//! none moves its epoch. A change no class names moves nothing either, such
//! as a node taking focus. It is counted as `unlisted` rather than guessed
//! into a class.
//!
//! **Layout moves every node at once.** A geometry or stacking change
//! (D-018(5)) invalidates every coordinate an agent holds for the view, so it
//! sets a floor under every node's epoch: [`TreeSlot::node_epoch`] is the
//! later of the node's own epoch and the last layout change.
//!
//! # Nodes in transition (P2.3.4)
//!
//! A node the shim pushes with the `in_transition` state is mid-move: its
//! bounds are a reading of an animation, not where it will be. The state is
//! the collector's to set (its relayout sweep found the node moved while the
//! app drew, `shim/include/a11y.h`, IN TRANSITION), and setting or clearing
//! it moves no node epoch: it is not on PRD Doc 2 §7's list, and it needs no
//! place there, because the compare-and-swap refuses an act aimed at such a
//! node whatever its epoch. v0 **refuses** rather than waits (plan 02,
//! P2.3.4): holding an actuation inside the core until a node settles would
//! hold it on the compositor loop for an interval the app chooses.
//!
//! What the refusal names is when to come back: the epoch at which the core
//! expects the node to settle ([`TreeSlot::settle_epoch`]). The core cannot
//! know an animation's length, so it measures. Every node in transition
//! carries the epoch its transition began at; when a later latch carries it
//! settled, the span from the one to the other is remembered for that node,
//! and as the view's last span. A node in transition is then expected to
//! settle one such span after its own began: its own last span when it has
//! one, which is what an animation that repeats has, and else the view's.
//! The estimate is never earlier than the view's next epoch, which is all a
//! first transition in a view gets. Epochs are not time, but while a node
//! moves the app draws, and each frame moves the counter, so a span in
//! epochs follows a span in frames. How often the first retry at the named
//! epoch finds the node settled is P2.3.4's measurement, not this module's
//! claim.
//!
//! **The counters** ([`InvalidationCounts`]) count every latch's work by
//! class: which nodes moved and why, which were inserted or removed, and
//! which changed in ways the list does not name. With them a measured false
//! reject or false accept can be traced to a class, so P2.3.7 can tune the
//! list. A list with no counters could only be guessed again. They are
//! traced at each latch, and the totals are kept on the slot.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};
use vitrin_protocol::tree::Node;

use super::delta::TreeHistory;
use super::identity::{Identity, Tier};
use super::naming::Naming;
use super::runs::same_text;
use super::scope::{same_places, NodeScope, TreeIndex};
use super::{ReadTree, Tree, EMPTY_TREE};
use crate::grants::{NodeSelector, NodeTarget, SeenNode};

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

/// A target-invalidating class, PRD Doc 2 §7's five and [`Self::Naming`]:
/// what moved a node's epoch (P2.3.1). Removal is not here: a removed node has no epoch left to
/// move, and is counted as `removed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Invalidation {
    /// Its bounds changed, appeared or went.
    Geometry,
    /// Its role changed.
    Role,
    /// It became disabled or enabled, hidden or shown.
    EnabledVisible,
    /// Its text changed, and it is a text target.
    Text,
    /// Its parent changed.
    Reparent,
    /// What names it changed: not on PRD Doc 2 §7's list, see
    /// [`super::naming`].
    Naming,
}

impl Invalidation {
    /// Every class: PRD Doc 2 §7's in its order, then the one added to it.
    #[cfg(test)]
    pub const ALL: [Invalidation; 6] = [
        Invalidation::Geometry,
        Invalidation::Role,
        Invalidation::EnabledVisible,
        Invalidation::Text,
        Invalidation::Reparent,
        Invalidation::Naming,
    ];
}

/// The `node_state` values PRD Doc 2 §7 calls "enabled/visible state".
const ENABLED_VISIBLE: [u32; 2] = [NodeState::Disabled as u32, NodeState::Hidden as u32];

/// Whether a node of `role` is a text target: a node that takes typed
/// text, so a change to its text is a change to what an action aimed at
/// it would edit. Every editable-text role of the pinned schema.
pub(crate) fn is_text_target(role: u32) -> bool {
    matches!(
        NodeRole::from_wire(role),
        Ok(NodeRole::TextInput
            | NodeRole::MultilineTextInput
            | NodeRole::SearchInput
            | NodeRole::DateInput
            | NodeRole::DateTimeInput
            | NodeRole::WeekInput
            | NodeRole::MonthInput
            | NodeRole::TimeInput
            | NodeRole::EmailInput
            | NodeRole::NumberInput
            | NodeRole::PasswordInput
            | NodeRole::PhoneNumberInput
            | NodeRole::UrlInput
            | NodeRole::EditableComboBox)
    )
}

/// How a node changed from one latched tree to the next, by class, `renamed`
/// being whether its naming did and `edited` whether it is a text target whose
/// text did: each class that applies, so a node that moved and was disabled
/// in one push counts under both.
fn invalidations(
    old: &Node,
    old_parent: Option<u32>,
    new: &Node,
    new_parent: Option<u32>,
    renamed: bool,
    edited: bool,
) -> Vec<Invalidation> {
    let mut out = Vec::new();
    if old.bounds != new.bounds {
        out.push(Invalidation::Geometry);
    }
    if old.role != new.role {
        out.push(Invalidation::Role);
    }
    let gate = |n: &Node| {
        ENABLED_VISIBLE
            .iter()
            .map(|s| n.states.binary_search(s).is_ok())
            .collect::<Vec<_>>()
    };
    if gate(old) != gate(new) {
        out.push(Invalidation::EnabledVisible);
    }
    if edited {
        out.push(Invalidation::Text);
    }
    if old_parent != new_parent {
        out.push(Invalidation::Reparent);
    }
    if renamed {
        out.push(Invalidation::Naming);
    }
    out
}

/// What per-node invalidation did, by class (P2.3.1's instrumentation, which
/// P2.3.7 attributes its false rejects and false accepts against).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InvalidationCounts {
    /// Nodes whose epoch moved because their bounds changed.
    pub geometry: u64,
    /// ... because their role changed.
    pub role: u64,
    /// ... because they became disabled or enabled, hidden or shown.
    pub enabled_visible: u64,
    /// ... because their text changed and they are a text target.
    pub text: u64,
    /// ... because their parent changed.
    pub reparent: u64,
    /// ... because what names them changed ([`super::naming`]).
    pub naming: u64,
    /// Nodes a latch carried whose record changed in a way no class names
    /// (a state such as `focused`, a clock's value). Their epoch did not
    /// move.
    pub unlisted: u64,
    /// Nodes a latch carried unchanged.
    pub kept: u64,
    /// Nodes a latch inserted under a fresh id: their epoch is that latch's.
    pub inserted: u64,
    /// Nodes a latch removed (including every node identity could not
    /// carry): no epoch is left for them.
    pub removed: u64,
    /// Geometry and stacking changes, each of which moved every node.
    pub layout: u64,
    /// Nodes a latch carried into transition (P2.3.4): `in_transition` set
    /// where the tree before did not have it.
    pub transitions: u64,
    /// Nodes a latch carried out of transition, still in the tree.
    pub settled: u64,
}

impl InvalidationCounts {
    fn count(&mut self, class: Invalidation) {
        match class {
            Invalidation::Geometry => self.geometry += 1,
            Invalidation::Role => self.role += 1,
            Invalidation::EnabledVisible => self.enabled_visible += 1,
            Invalidation::Text => self.text += 1,
            Invalidation::Reparent => self.reparent += 1,
            Invalidation::Naming => self.naming += 1,
        }
    }

    fn add(&mut self, other: &InvalidationCounts) {
        self.geometry += other.geometry;
        self.role += other.role;
        self.enabled_visible += other.enabled_visible;
        self.text += other.text;
        self.reparent += other.reparent;
        self.naming += other.naming;
        self.unlisted += other.unlisted;
        self.kept += other.kept;
        self.inserted += other.inserted;
        self.removed += other.removed;
        self.layout += other.layout;
        self.transitions += other.transitions;
        self.settled += other.settled;
    }
}

/// Why a node is stale against an expected epoch (P2.3.7's attribution):
/// which classes moved it past that epoch, and what else
/// did. A set, since one push can move a node in several ways. Built for the
/// flight recorder by [`TreeSlot::stale_cause`]; the compare-and-swap never
/// decides on it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Moved(u16);

impl Moved {
    /// The node was inserted under a fresh id, so its epoch is its latch's:
    /// new to the page, or an element identity could not carry (P2.2.1).
    const INSERTED: u16 = 1 << 6;
    /// The view's geometry or stacking changed, which moves every node.
    const LAYOUT: u16 = 1 << 7;
    /// The stored tree holds the node in transition (P2.3.4).
    const TRANSITION: u16 = 1 << 8;
    /// No tree the core stores holds the node: it was removed, or the view
    /// has no tree.
    const GONE: u16 = 1 << 9;
    /// A click's target has no point in the view to click.
    const UNPOINTABLE: u16 = 1 << 10;
    /// A `type_into` target is not the tree's one focused node.
    const UNFOCUSED: u16 = 1 << 11;
    /// Every member's label, in bit order.
    const LABELS: [&'static str; 12] = [
        "geometry",
        "role",
        "enabled_visible",
        "text",
        "reparent",
        "naming",
        "inserted",
        "layout",
        "in_transition",
        "gone",
        "no_point",
        "not_focused",
    ];

    fn class(class: Invalidation) -> u16 {
        1 << class as u16
    }

    /// The node is gone (see [`Self::GONE`]).
    pub fn gone() -> Self {
        Moved(Self::GONE)
    }

    /// `self`, and the click had no point to land on.
    pub fn unpointable(self) -> Self {
        Moved(self.0 | Self::UNPOINTABLE)
    }

    /// `self`, and the typing target was not the focused node.
    pub fn unfocused(self) -> Self {
        Moved(self.0 | Self::UNFOCUSED)
    }

    /// The members' labels, in bit order. Empty only for a node whose epoch
    /// is not past the expected one and that is not in transition, which a
    /// stale answer never names.
    pub fn labels(self) -> impl Iterator<Item = &'static str> {
        Self::LABELS
            .into_iter()
            .enumerate()
            .filter(move |(bit, _)| self.0 & (1 << bit) != 0)
            .map(|(_, label)| label)
    }
}

/// A version named from inside a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// The version the tree holding this was latched at, [`Current::since`]:
    /// unknown while the tree is being prepared.
    Latch,
    /// An earlier tree's.
    Version(u32),
}

impl At {
    /// The version, for a tree latched at `since`.
    fn version(self, since: u32) -> u32 {
        match self {
            At::Latch => since,
            At::Version(version) => version,
        }
    }
}

/// A node's own epoch (P2.3.1), and what set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NodeEpoch {
    at: At,
    /// The classes of the change at `at`, or [`Moved::INSERTED`].
    why: u16,
}

/// child id -> parent id, for every non-root node of `tree`.
fn parents(tree: &Tree) -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    for (&id, node) in &tree.nodes {
        for &child in &node.children {
            out.insert(child, id);
        }
    }
    out
}

/// The node epochs of `new` against the tree it replaces and that tree's
/// node epochs. `counts` gets this latch's work.
fn node_epochs(
    prev: Option<&Current>,
    new: &Tree,
    new_namings: &HashMap<u32, Naming>,
    counts: &mut InvalidationCounts,
) -> BTreeMap<u32, NodeEpoch> {
    let inserted = NodeEpoch {
        at: At::Latch,
        why: Moved::INSERTED,
    };
    let new_parents = parents(new);
    let Some(prev) = prev else {
        counts.inserted += new.nodes.len() as u64;
        return new.nodes.keys().map(|&id| (id, inserted)).collect();
    };
    let old_tree = &prev.tree.tree;
    let old_parents = parents(old_tree);
    let mut out = BTreeMap::new();
    for (&id, node) in &new.nodes {
        let epoch = match (old_tree.nodes.get(&id), prev.node_epochs.get(&id)) {
            (Some(old), Some(&was)) => {
                let classes = invalidations(
                    old,
                    old_parents.get(&id).copied(),
                    node,
                    new_parents.get(&id).copied(),
                    prev.namings.get(&id) != new_namings.get(&id),
                    is_text_target(node.role) && !same_text(old_tree, old, new, node),
                );
                if classes.is_empty() {
                    if old == node {
                        counts.kept += 1;
                    } else {
                        counts.unlisted += 1;
                    }
                    NodeEpoch {
                        at: At::Version(was.at.version(prev.since)),
                        why: was.why,
                    }
                } else {
                    let mut why = 0;
                    for class in classes {
                        counts.count(class);
                        why |= Moved::class(class);
                    }
                    NodeEpoch { at: At::Latch, why }
                }
            }
            _ => {
                counts.inserted += 1;
                inserted
            }
        };
        out.insert(id, epoch);
    }
    counts.removed += old_tree
        .nodes
        .keys()
        .filter(|id| !new.nodes.contains_key(id))
        .count() as u64;
    out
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
///
/// And the per-node epochs (P2.3.1), which live with the tree they describe
/// and so go wherever it goes, with the view's last layout change beside
/// them.
#[derive(Debug, Default)]
pub(crate) struct TreeSlot {
    /// Shared with the worker preparing the next tree against it.
    current: Option<Arc<Current>>,
    history: TreeHistory,
    epoch: ViewEpoch,
    identity: Identity,
    /// The view epoch at its last geometry or stacking change: no node's
    /// epoch reads lower (`0` before any).
    layout_floor: u32,
    /// Everything per-node invalidation has done in this view.
    counts: InvalidationCounts,
    /// The span of the last transition any node of the view completed.
    view_span: u32,
}

/// The stored tree, and the first version it was current at: it stays
/// current, re-stamped, until the next latch or until the slot empties.
#[derive(Debug)]
struct Current {
    tree: ReadTree,
    since: u32,
    /// Every node's own epoch, by core id (P2.3.1), and what set it.
    node_epochs: BTreeMap<u32, NodeEpoch>,
    /// Every node in transition, by core id, and the version its transition
    /// began at (P2.3.4).
    transitions: BTreeMap<u32, At>,
    /// Every node whose transition this tree ended, by core id, and the
    /// version it began at: its last span is from there to `since`.
    settled: BTreeMap<u32, u32>,
    /// The span, in epochs, of the last transition of every other node that
    /// has had one, by core id.
    spans: BTreeMap<u32, u32>,
    /// What names every node, by core id ([`super::naming`]).
    namings: HashMap<u32, Naming>,
    /// What judging a use reads of `tree`.
    index: TreeIndex,
}

impl Current {
    /// The span, in epochs, of node `id`'s last completed transition.
    fn span(&self, id: u32) -> Option<u32> {
        let ended_here = self.settled.get(&id).map(|began| self.since - began);
        ended_here.or_else(|| self.spans.get(&id).copied())
    }
}

/// Trees up to this many nodes are freed where they are dropped: starting a
/// thread costs more.
const FREED_IN_PLACE: usize = 512;

impl Drop for Current {
    /// Freeing a tree walks every allocation in it, which for the largest is
    /// tens of milliseconds, and trees are dropped on the event loop. So a
    /// large one is freed on a thread of its own. One per tree latched, and
    /// what a shim may latch is bounded ([`super::worker::NodeBudget`]).
    fn drop(&mut self) {
        if self.tree.tree.nodes.len() <= FREED_IN_PLACE {
            return;
        }
        let parts = (
            std::mem::take(&mut self.tree.tree),
            std::mem::take(&mut self.node_epochs),
            std::mem::take(&mut self.transitions),
            std::mem::take(&mut self.settled),
            std::mem::take(&mut self.spans),
            std::mem::take(&mut self.index),
        );
        // With no thread to be had, the closure is dropped here, and `parts`
        // with it: late, and still freed.
        let _ = std::thread::Builder::new()
            .name("vitrin-tree-free".into())
            .spawn(move || drop(parts));
    }
}

/// The nodes of `new` that carry `in_transition`, each with the version its
/// transition began at: kept from `prev` for a node that was already in
/// transition, this latch's for one that just entered it. And each node
/// `prev` held in transition that `new` holds settled, with the version its
/// transition began at.
fn transitions(
    prev: Option<&Current>,
    new: &Tree,
    counts: &mut InvalidationCounts,
) -> (BTreeMap<u32, At>, BTreeMap<u32, u32>) {
    let began_before = |id: u32| {
        let prev = prev?;
        Some(prev.transitions.get(&id)?.version(prev.since))
    };
    let flag = NodeState::InTransition as u32;
    let mut now = BTreeMap::new();
    let mut settled = BTreeMap::new();
    for (&id, node) in &new.nodes {
        let before = began_before(id);
        if node.states.binary_search(&flag).is_ok() {
            if before.is_none() {
                counts.transitions += 1;
            }
            now.insert(id, before.map_or(At::Latch, At::Version));
        } else if let Some(began) = before {
            counts.settled += 1;
            settled.insert(id, began);
        }
    }
    (now, settled)
}

/// What the next tree of a view is prepared against: the tree the view shows
/// and its ids, as they are when a commit asks for it. `Send`, and a snapshot:
/// nothing the slot does meanwhile changes it.
#[derive(Debug)]
pub(crate) struct LatchBase {
    prev: Option<Arc<Current>>,
    identity: Identity,
}

/// A tree ready to be latched, all of its size-dependent work done.
#[derive(Debug)]
pub(crate) struct Prepared {
    /// What it was prepared against. Good for nothing else.
    base: Option<Arc<Current>>,
    identity: Identity,
    /// Its `since` is set at the latch. `None` once the view has handed out
    /// every node id.
    next: Option<Current>,
    counts: InvalidationCounts,
    /// [`Self::same_places`].
    same_places: bool,
}

impl Prepared {
    /// Whether it holds exactly the nodes of the tree it replaces, nested as
    /// they were and with the bounds they had, so that every `node:` grant
    /// covers what it covered ([`super::scope::same_places`]). Worked out with
    /// the tree, off the event loop.
    pub fn same_places(&self) -> bool {
        self.same_places
    }

    /// The tree's nodes and encoded bytes, for the log and the accounting.
    pub fn size(&self) -> (usize, usize) {
        self.next
            .as_ref()
            .map_or((0, 0), |n| (n.tree.tree.nodes.len(), n.tree.bytes.len()))
    }
}

impl LatchBase {
    /// Rebind `pushed` to core ids against the tree it will replace, derive
    /// its node epochs, and encode it: everything about a latch that takes
    /// longer the larger the tree. Runs on the connection's worker thread.
    ///
    /// `pushed` is in the shim's ids; what is stored, and served, is the
    /// same tree in core ids, re-encoded. A shim's ids are preorder
    /// positions that mean nothing in its next push, so they never leave
    /// the core.
    pub fn prepare(self, pushed: ReadTree) -> Prepared {
        let LatchBase { prev, mut identity } = self;
        let mut counts = InvalidationCounts::default();
        let rebound = match identity.rebind(prev.as_ref().map(|c| &c.tree.tree), pushed.tree) {
            Ok(rebound) => rebound,
            Err(exhausted) => {
                tracing::warn!("{exhausted}: the view's tree is dropped");
                return Prepared {
                    base: prev,
                    identity,
                    next: None,
                    counts,
                    same_places: false,
                };
            }
        };
        let of_tier = |tier| rebound.tiers.iter().filter(|t| **t == tier).count();
        tracing::trace!(
            by_key = of_tier(Tier::SourceKey),
            by_fingerprint = of_tier(Tier::Fingerprint),
            fresh = of_tier(Tier::Fresh),
            invalidated = rebound.invalidated.len(),
            "node identity"
        );
        let namings = Naming::of(&rebound.tree);
        let node_epochs = node_epochs(prev.as_deref(), &rebound.tree, &namings, &mut counts);
        let (transitions, settled) = transitions(prev.as_deref(), &rebound.tree, &mut counts);
        let spans = prev
            .iter()
            .flat_map(|prev| {
                let ids = prev.spans.keys().chain(prev.settled.keys());
                ids.filter_map(|&id| Some((id, prev.span(id)?)))
            })
            .filter(|(id, _)| rebound.tree.nodes.contains_key(id) && !settled.contains_key(id))
            .collect();
        tracing::trace!(?counts, "node epochs");
        let index = TreeIndex::of(&rebound.tree);
        Prepared {
            same_places: prev
                .as_ref()
                .is_some_and(|p| same_places(&p.tree.tree, &rebound.tree)),
            base: prev,
            identity,
            next: Some(Current {
                index,
                tree: ReadTree {
                    bytes: rebound.tree.encode().into(),
                    tree: rebound.tree,
                },
                since: 0,
                node_epochs,
                transitions,
                settled,
                spans,
                namings,
            }),
            counts,
        }
    }
}

impl TreeSlot {
    /// What to prepare the view's next tree against.
    pub fn latch_base(&self) -> LatchBase {
        LatchBase {
            prev: self.current.clone(),
            identity: self.identity.clone(),
        }
    }

    /// Latch a committed tree: move the epoch and swap the prepared tree in,
    /// as one step whose cost does not depend on the tree. Returns the
    /// version it is served at, or `None` when the epoch is spent or the view
    /// has handed out every node id, in which case the slot empties rather
    /// than serving a tree under a reused number.
    pub fn finish(&mut self, prepared: Prepared) -> Option<u32> {
        let Some(version) = self.epoch.bump(EpochCause::Tree) else {
            self.empty();
            return None;
        };
        // A connection has one commit in hand at a time and a realm one
        // connection, so nothing can have latched since `latch_base`. If
        // something had, the ids `prepared` carries could already name other
        // nodes, so it would have to go.
        let current = self.current.as_ref().map(Arc::as_ptr);
        if prepared.base.as_ref().map(Arc::as_ptr) != current {
            tracing::error!(version, "a tree was prepared against another tree: dropped");
            self.empty();
            return None;
        }
        self.identity = prepared.identity;
        let Some(mut next) = prepared.next else {
            self.empty();
            return None;
        };
        next.since = version;
        if let Some((_, began)) = next.settled.last_key_value() {
            self.view_span = version - began;
        }
        self.counts.add(&prepared.counts);
        if let Some(old) = self.current.replace(Arc::new(next)) {
            // Current from its latch until the step before this one.
            self.history.retire(
                old.since,
                version - 1,
                Arc::clone(&old.tree.bytes),
                old.tree.tree.nodes.len(),
            );
        }
        Some(version)
    }

    /// Both halves at once, for a test that has a tree and wants it latched.
    #[cfg(test)]
    pub fn latch(&mut self, pushed: ReadTree) -> Option<u32> {
        self.finish(self.latch_base().prepare(pushed))
    }

    /// Move the epoch for a change that is not a tree: a frame, the view's
    /// geometry, its stacking. The stored tree stays, now current at the new
    /// value. `None` when spent, and the slot empties as in [`Self::finish`].
    ///
    /// A geometry or stacking change moves every node's epoch with it
    /// (P2.3.1): it invalidates every coordinate an agent holds for the view.
    /// A frame moves none: a repaint with no tree change is cosmetic.
    pub fn bump(&mut self, cause: EpochCause) -> Option<u32> {
        let moved = self.epoch.bump(cause);
        match moved {
            None => self.empty(),
            Some(at) if matches!(cause, EpochCause::Geometry | EpochCause::Stacking) => {
                self.layout_floor = at;
                self.counts.layout += 1;
            }
            Some(_) => {}
        }
        moved
    }

    /// Node `id`'s epoch (P2.3.1): the view epoch at which it last changed
    /// in one of PRD Doc 2 §7's target-invalidating ways, or at which the
    /// view's layout last changed if that is later. `None` when the stored
    /// tree has no such node, which is every removed node's answer and
    /// every answer when no tree is stored: no expected epoch matches it.
    // Read by the chokepoint's compare-and-swap, its one caller outside
    // this module (`enforcement::compare_and_swap`, P2.3.2).
    pub fn node_epoch(&self, id: u32) -> Option<u32> {
        let current = self.current.as_ref()?;
        let own = current.node_epochs.get(&id)?.at.version(current.since);
        Some(own.max(self.layout_floor))
    }

    /// Why node `id` is stale against `expected` (P2.3.7's attribution):
    /// the classes of the change that set its own epoch, if that epoch is
    /// past `expected`; `layout` if the view's layout changed after it;
    /// `in_transition` if the stored tree holds it so; `gone` if no stored
    /// tree holds it. Only its last change is named: a node that moved and
    /// was later disabled, both after `expected`, reads `enabled_visible`.
    /// For the flight recorder alone: the compare-and-swap decides on
    /// [`Self::node_epoch`] and [`Self::settle_epoch`], never on this.
    // Read by `enforcement::compare_and_swap`, on its stale answer only.
    pub fn stale_cause(&self, id: u32, expected: u32) -> Moved {
        let Some((current, own)) = self
            .current
            .as_ref()
            .and_then(|c| Some((c, c.node_epochs.get(&id)?)))
        else {
            return Moved::gone();
        };
        let mut why = 0;
        if own.at.version(current.since) > expected {
            why |= own.why;
        }
        if self.layout_floor > expected {
            why |= Moved::LAYOUT;
        }
        if current.transitions.contains_key(&id) {
            why |= Moved::TRANSITION;
        }
        Moved(why)
    }

    /// The epoch at which node `id` is expected to settle, iff the stored
    /// tree holds it in transition (P2.3.4): one span after its transition
    /// began, the node's own last span or else the view's, and never earlier
    /// than the view's next epoch. `None` for a node not in transition. A
    /// counter at `u32::MAX` has no next epoch, and names `u32::MAX`, which
    /// it will not reach again: an act there is refused all the same.
    // Read by the chokepoint's compare-and-swap, its one caller outside
    // this module (`enforcement::compare_and_swap`), which refuses an act
    // aimed at such a node whatever its epoch.
    pub fn settle_epoch(&self, id: u32) -> Option<u32> {
        let current = self.current.as_ref()?;
        let began = current.transitions.get(&id)?.version(current.since);
        let span = current.span(id).unwrap_or(self.view_span);
        let next = self.epoch.current().saturating_add(1);
        Some(began.saturating_add(span).max(next))
    }

    /// What per-node invalidation has done in this view, by class.
    pub fn invalidation_counts(&self) -> InvalidationCounts {
        self.counts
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

    /// The [`TreeIndex`] of [`Self::tree`]: built with the tree, off the event
    /// loop, and dropped with it, so a use never pays for the tree's size.
    pub fn index(&self) -> Option<&TreeIndex> {
        self.current.as_ref().map(|c| &c.index)
    }

    /// Node `node` as the tree has it now, for a petition over it: a target
    /// that is good for as long as the same text names the node. One the tree
    /// does not hold gives a target that covers nothing.
    pub fn target(&self, node: NodeSelector) -> NodeTarget {
        let current = self.current.as_ref();
        let seen = current.and_then(|c| {
            Some(SeenNode {
                role: c.tree.tree.nodes.get(&node.id())?.role,
                naming: *c.namings.get(&node.id())?,
            })
        });
        NodeTarget {
            selector: node,
            seen,
        }
    }

    /// Whether what `target` names is still what it was asked for as: in the
    /// tree, and named by the text that named it then. While it is not, a
    /// grant over it covers nothing.
    pub fn still_names(&self, target: NodeTarget) -> bool {
        let now = self
            .current
            .as_ref()
            .and_then(|c| c.namings.get(&target.selector.id()));
        now.is_some() && now == target.seen.as_ref().map(|s| &s.naming)
    }

    /// Whether the tree holds `node` where a grant over `scope` reaches it: in
    /// that node's subtree, while the same text names it, and anywhere for a
    /// grant over the whole realm.
    pub fn reaches(&self, scope: Option<NodeTarget>, node: u32) -> bool {
        let Some(target) = scope else {
            return self.tree().is_some_and(|t| t.nodes.contains_key(&node));
        };
        self.still_names(target)
            && NodeScope::of(self.index(), target.selector, None, (0, 0)).holds(node)
    }

    /// The source key that names `node` to the shim that pushed the tree
    /// (P2.3.9): its record's own, `None` when it carries none or another
    /// record of the tree carries the same one.
    pub fn source_key(&self, node: u32) -> Option<&[u8]> {
        let current = self.current.as_ref()?;
        if current.index.shares_its_key(node) {
            return None;
        }
        let record = current.tree.tree.nodes.get(&node)?;
        record
            .properties
            .get(&NodeProperty::SourceKey.to_wire())
            .map(Vec::as_slice)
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
                            .stage(sealed(&tree).into(), tree.len() as u32, m.serial)
                            .unwrap();
                    }
                    // A commit: new pixels, then the staged tree if any,
                    // in the shim server's order.
                    2 | 3 => {
                        let scene = scenes.scene_mut(realm);
                        scene.commit(SurfaceContent::from_rgba(client_pixels(8, 8), 8, 8).unwrap());
                        let m = &mut models[r];
                        m.epoch += 1;
                        if let Some(staged) = m.pending.take() {
                            let tree = staged.read().unwrap();
                            let bytes = tree.bytes.as_ref().into();
                            let prepared = scene.tree_slot().latch_base().prepare(tree);
                            assert_eq!(scene.commit_tree(prepared), Some(m.epoch + 1));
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

    // --- per-node epochs (P2.3.1) -------------------------------------------

    /// One node of the table's trees: its role, bounds, states, name and
    /// value, with a source key so identity carries it by tier 1.
    fn node(role: NodeRole, key: &str, at: (i32, i32), states: &[NodeState]) -> Node {
        let mut n = Node {
            role: role.to_wire(),
            bounds: Some(vitrin_protocol::tree::Bounds {
                x: at.0,
                y: at.1,
                width: 80,
                height: 20,
            }),
            states: states.iter().map(|s| *s as u32).collect(),
            ..Node::default()
        };
        n.properties
            .insert(NodeProperty::SourceKey.to_wire(), key.as_bytes().to_vec());
        n.properties
            .insert(NodeProperty::Name.to_wire(), key.as_bytes().to_vec());
        n
    }

    /// The table's base tree, in shim ids (preorder positions):
    ///
    /// ```text
    /// 1 window
    /// ├── 2 group "form"
    /// │   ├── 3 button "target"
    /// │   ├── 4 button "sibling"
    /// │   └── 5 text_input "field" (value "a")
    /// └── 6 group "other"
    /// ```
    fn base() -> Tree {
        let mut window = node(NodeRole::Window, "window", (0, 0), &[]);
        window.children = vec![2, 6];
        let mut form = node(NodeRole::Group, "form", (0, 0), &[]);
        form.children = vec![3, 4, 5];
        let mut field = node(NodeRole::TextInput, "field", (0, 60), &[]);
        field
            .properties
            .insert(NodeProperty::Value.to_wire(), b"a".to_vec());
        Tree {
            root: 1,
            nodes: BTreeMap::from([
                (1, window),
                (2, form),
                (3, node(NodeRole::Button, "target", (0, 0), &[])),
                (4, node(NodeRole::Button, "sibling", (0, 30), &[])),
                (5, field),
                (6, node(NodeRole::Group, "other", (100, 0), &[])),
            ]),
        }
    }

    fn read(tree: &Tree) -> ReadTree {
        ReadTree::read(tree.encode().into_boxed_slice()).unwrap()
    }

    /// The core id the slot gave the node whose source key is `key`.
    fn core_id(slot: &TreeSlot, key: &str) -> u32 {
        let k = NodeProperty::SourceKey.to_wire();
        let tree = slot.tree().expect("a tree is stored");
        let found: Vec<u32> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.properties.get(&k).map(Vec::as_slice) == Some(key.as_bytes()))
            .map(|(&id, _)| id)
            .collect();
        assert_eq!(found.len(), 1, "one node keyed {key}");
        found[0]
    }

    /// One cell of PRD Doc 2 §7's table: a mutation of the base tree, the
    /// node it is aimed at, and whether that node's epoch must move.
    struct Cell {
        class: &'static str,
        target: &'static str,
        invalidating: bool,
        mutate: fn(&mut Tree),
    }

    const TABLE: [Cell; 8] = [
        // Target-invalidating (bump).
        Cell {
            class: "geometry",
            target: "target",
            invalidating: true,
            mutate: |t| t.nodes.get_mut(&3).unwrap().bounds.as_mut().unwrap().y += 5,
        },
        Cell {
            class: "role",
            target: "target",
            invalidating: true,
            mutate: |t| t.nodes.get_mut(&3).unwrap().role = NodeRole::Link.to_wire(),
        },
        Cell {
            class: "enabled/visible state",
            target: "target",
            invalidating: true,
            mutate: |t| t.nodes.get_mut(&3).unwrap().states = vec![NodeState::Disabled as u32],
        },
        Cell {
            class: "text content of a text target",
            target: "field",
            invalidating: true,
            mutate: |t| {
                t.nodes
                    .get_mut(&5)
                    .unwrap()
                    .properties
                    .insert(NodeProperty::Value.to_wire(), b"ab".to_vec());
            },
        },
        Cell {
            class: "removal or reparenting",
            target: "target",
            invalidating: true,
            mutate: |t| {
                t.nodes.get_mut(&2).unwrap().children.retain(|&c| c != 3);
                t.nodes.get_mut(&6).unwrap().children.push(3);
            },
        },
        // Non-invalidating (no bump).
        Cell {
            class: "unrelated sibling update",
            target: "target",
            invalidating: false,
            mutate: |t| {
                t.nodes
                    .get_mut(&4)
                    .unwrap()
                    .properties
                    .insert(NodeProperty::Name.to_wire(), b"renamed".to_vec());
                let mut added = node(NodeRole::Button, "added", (0, 90), &[]);
                added.children.clear();
                t.nodes.insert(7, added);
                t.nodes.get_mut(&2).unwrap().children.push(7);
            },
        },
        Cell {
            class: "cosmetic repaint",
            target: "target",
            invalidating: false,
            mutate: |_| {},
        },
        Cell {
            class: "animation of another node",
            target: "target",
            invalidating: false,
            mutate: |t| {
                let sib = t.nodes.get_mut(&4).unwrap();
                sib.bounds.as_mut().unwrap().x += 7;
                sib.states = vec![NodeState::InTransition as u32];
            },
        },
    ];

    #[test]
    fn prd_7s_table_moves_a_nodes_epoch_for_the_five_and_not_for_the_three() {
        assert_eq!(TABLE.iter().filter(|c| c.invalidating).count(), 5);
        assert_eq!(TABLE.iter().filter(|c| !c.invalidating).count(), 3);
        for cell in &TABLE {
            let mut slot = TreeSlot::default();
            let first = slot.latch(read(&base())).unwrap();
            let id = core_id(&slot, cell.target);
            assert_eq!(
                slot.node_epoch(id),
                Some(first),
                "{}: starts at its latch",
                cell.class
            );
            // A repaint with no tree change, then the mutation's push.
            slot.bump(EpochCause::Frame).unwrap();
            let mut tree = base();
            (cell.mutate)(&mut tree);
            let second = slot.latch(read(&tree)).unwrap();
            let after = slot.node_epoch(id);
            if cell.invalidating {
                assert_ne!(
                    after,
                    Some(first),
                    "{}: an action aimed at node {id} with the epoch it was observed at must \
                     be stale",
                    cell.class
                );
                if let Some(e) = after {
                    assert_eq!(
                        e, second,
                        "{}: it moved to the latch that changed it",
                        cell.class
                    );
                }
            } else {
                assert_eq!(
                    after,
                    Some(first),
                    "{}: node {id}'s epoch must not move (the view's moved to {second})",
                    cell.class
                );
            }
        }
    }

    #[test]
    fn each_invalidating_cell_is_counted_under_its_own_class() {
        // The cells whose node identity carries (the role cell's node is not
        // carried: tier 1 needs an equal role, so it is removed and inserted).
        type Read = fn(&InvalidationCounts) -> u64;
        let expect: [(&str, Read); 5] = [
            ("geometry", |c| c.geometry),
            ("role", |c| c.removed.min(1) * c.inserted.min(1)),
            ("enabled/visible state", |c| c.enabled_visible),
            ("text content of a text target", |c| c.text),
            ("removal or reparenting", |c| c.reparent),
        ];
        for (cell, (class, read_count)) in TABLE.iter().filter(|c| c.invalidating).zip(expect) {
            assert_eq!(cell.class, class);
            let mut slot = TreeSlot::default();
            slot.latch(read(&base())).unwrap();
            let before = slot.invalidation_counts();
            let mut tree = base();
            (cell.mutate)(&mut tree);
            slot.latch(read(&tree)).unwrap();
            let mut delta = slot.invalidation_counts();
            delta.inserted -= before.inserted;
            assert_eq!(
                read_count(&delta),
                1,
                "{class}: counted once, under its class"
            );
        }
        // The non-invalidating cells move no class counter.
        for cell in TABLE.iter().filter(|c| !c.invalidating) {
            let mut slot = TreeSlot::default();
            slot.latch(read(&base())).unwrap();
            let mut tree = base();
            (cell.mutate)(&mut tree);
            slot.latch(read(&tree)).unwrap();
            let c = slot.invalidation_counts();
            let target = c.geometry + c.role + c.enabled_visible + c.text + c.reparent;
            let sibling_moved = u64::from(cell.class == "animation of another node");
            assert_eq!(
                target, sibling_moved,
                "{}: only the animated sibling's own geometry is counted",
                cell.class
            );
        }
        assert_eq!(
            Invalidation::ALL.len(),
            6,
            "PRD 7's five, and naming, which has its own tests"
        );
    }

    /// The table's base tree with the field's text in runs (P2.2.9), keyed as
    /// the shim keys them; `None` is the mark of a text that goes on.
    fn long_field(runs: &[Option<&str>]) -> Tree {
        let mut t = base();
        let field = t.nodes.get_mut(&5).unwrap();
        field.properties.remove(&NodeProperty::Value.to_wire());
        field.children = (7..7 + runs.len() as u32).collect();
        for (i, text) in runs.iter().enumerate() {
            let mut run = super::super::runs::tests::run(*text);
            run.properties.insert(
                NodeProperty::SourceKey.to_wire(),
                format!("field\0{}", i + 1).into_bytes(),
            );
            t.nodes.insert(7 + i as u32, run);
        }
        t
    }

    #[test]
    fn an_edit_in_any_run_moves_the_text_target_and_a_new_cut_does_not() {
        let mut slot = TreeSlot::default();
        let first = slot
            .latch(read(&long_field(&[Some("one\n"), Some("two\n")])))
            .unwrap();
        let field = core_id(&slot, "field");
        let run = core_id(&slot, "field\u{0}2");
        let target = core_id(&slot, "target");

        // The same bytes, cut elsewhere, and in one more run.
        slot.latch(read(&long_field(&[Some("one\nt"), Some("wo"), Some("\n")])))
            .unwrap();
        assert_eq!(slot.node_epoch(field), Some(first), "no text changed");
        assert_eq!(core_id(&slot, "field\u{0}2"), run, "a run keeps its id");
        assert_eq!(slot.invalidation_counts().text, 0);

        // An edit in the last run.
        let edited = slot
            .latch(read(&long_field(&[
                Some("one\nt"),
                Some("wo"),
                Some("!\n"),
            ])))
            .unwrap();
        assert_eq!(slot.node_epoch(field), Some(edited));
        assert_eq!(cause(&slot, field, first), ["text"]);
        assert_eq!(
            slot.invalidation_counts().text,
            1,
            "the field, not its runs"
        );
        assert_eq!(
            slot.node_epoch(target),
            Some(first),
            "nor what is beside it"
        );

        // The text now goes on past what is served.
        let cut = slot
            .latch(read(&long_field(&[
                Some("one\nt"),
                Some("wo"),
                Some("!\n"),
                None,
            ])))
            .unwrap();
        assert_eq!(slot.node_epoch(field), Some(cut));

        // Short again: the text is a `value`, and this one is another text.
        let short = slot.latch(read(&base())).unwrap();
        assert_eq!(slot.node_epoch(field), Some(short));
        assert_eq!(slot.node_epoch(run), None, "the runs are gone");
    }

    #[test]
    fn removing_the_target_leaves_it_no_epoch() {
        let mut slot = TreeSlot::default();
        slot.latch(read(&base())).unwrap();
        let id = core_id(&slot, "target");
        let mut tree = base();
        tree.nodes.get_mut(&2).unwrap().children.retain(|&c| c != 3);
        tree.nodes.remove(&3);
        slot.latch(read(&tree)).unwrap();
        assert_eq!(
            slot.node_epoch(id),
            None,
            "no expected epoch matches a removed node"
        );
        assert_eq!(slot.invalidation_counts().removed, 1);
    }

    #[test]
    fn a_layout_change_moves_every_node() {
        for cause in [EpochCause::Geometry, EpochCause::Stacking] {
            let mut slot = TreeSlot::default();
            let first = slot.latch(read(&base())).unwrap();
            let ids: Vec<u32> = slot.tree().unwrap().nodes.keys().copied().collect();
            assert!(ids.iter().all(|&id| slot.node_epoch(id) == Some(first)));
            let moved = slot.bump(cause).unwrap();
            for &id in &ids {
                assert_eq!(
                    slot.node_epoch(id),
                    Some(moved),
                    "{cause:?}: node {id} moved"
                );
            }
            // A later push that changes one node moves only that one again,
            // and none reads below the layout change.
            let mut tree = base();
            tree.nodes.get_mut(&4).unwrap().bounds.as_mut().unwrap().y += 1;
            let third = slot.latch(read(&tree)).unwrap();
            let sibling = core_id(&slot, "sibling");
            for &id in &ids {
                let want = if id == sibling { third } else { moved };
                assert_eq!(slot.node_epoch(id), Some(want), "{cause:?}: node {id}");
            }
            assert_eq!(slot.invalidation_counts().layout, 1);
        }
    }

    #[test]
    fn a_frame_and_a_focus_move_no_node_and_a_rename_moves_it() {
        let mut slot = TreeSlot::default();
        let first = slot.latch(read(&base())).unwrap();
        let target = core_id(&slot, "target");
        slot.bump(EpochCause::Frame).unwrap();
        assert_eq!(
            slot.node_epoch(target),
            Some(first),
            "a repaint is cosmetic"
        );
        // Taking focus is in no class: counted, and the epoch stays.
        let mut tree = base();
        tree.nodes.get_mut(&3).unwrap().states = vec![NodeState::Focused as u32];
        slot.latch(read(&tree)).unwrap();
        assert_eq!(slot.node_epoch(target), Some(first));
        assert_eq!(slot.invalidation_counts().unlisted, 1);
        // A button that now says something else is another button to whoever
        // observed it: not on PRD 7's list, and stale all the same.
        tree.nodes
            .get_mut(&3)
            .unwrap()
            .properties
            .insert(NodeProperty::Name.to_wire(), b"Save".to_vec());
        let renamed = slot.latch(read(&tree)).unwrap();
        assert_eq!(core_id(&slot, "target"), target, "carried by its key");
        assert_eq!(slot.node_epoch(target), Some(renamed));
        assert_eq!(slot.invalidation_counts().naming, 1);
    }

    /// GHSA-xrf2-jw24-f5hh, the second route: a virtual list draws another
    /// row into the same toolkit objects, so every key and role is as it was
    /// and the button did not move. Its id carries; an act at the epoch it
    /// was observed at must be stale all the same.
    #[test]
    fn a_recycled_rows_button_is_stale_at_the_epoch_it_was_observed_at() {
        let rows = |first: &str| {
            let mut list = node(NodeRole::List, "list", (0, 0), &[]);
            list.children = vec![2, 4];
            let mut nodes = BTreeMap::new();
            for (row, key, who) in [(2, "a", first), (4, "b", "Invoice from Carol")] {
                let mut item = node(NodeRole::ListItem, &format!("row-{key}"), (0, 0), &[]);
                item.properties
                    .insert(NodeProperty::Name.to_wire(), who.as_bytes().to_vec());
                item.children = vec![row + 1];
                let mut del = node(NodeRole::Button, &format!("del-{key}"), (60, 0), &[]);
                del.properties
                    .insert(NodeProperty::Name.to_wire(), b"Delete".to_vec());
                nodes.insert(row, item);
                nodes.insert(row + 1, del);
            }
            nodes.insert(1, list);
            Tree { root: 1, nodes }
        };
        let mut slot = TreeSlot::default();
        let observed = slot.latch(read(&rows("Invoice from Alice"))).unwrap();
        let (recycled, beside) = (core_id(&slot, "del-a"), core_id(&slot, "del-b"));
        let now = slot.latch(read(&rows("Invoice from Bob"))).unwrap();
        assert_eq!(core_id(&slot, "del-a"), recycled, "the object is the same");
        assert_eq!(slot.node_epoch(recycled), Some(now));
        assert_eq!(
            slot.stale_cause(recycled, observed)
                .labels()
                .collect::<Vec<_>>(),
            ["naming"]
        );
        assert_eq!(slot.node_epoch(beside), Some(observed), "another row");
        assert_eq!(slot.invalidation_counts().naming, 2, "the row, its button");
    }

    #[test]
    fn a_cleared_slot_has_no_node_epochs_and_a_node_epoch_is_a_view_epoch() {
        let mut slot = TreeSlot::default();
        let first = slot.latch(read(&base())).unwrap();
        let id = core_id(&slot, "target");
        slot.clear();
        assert_eq!(slot.node_epoch(id), None);
        let next = slot.latch(read(&base())).unwrap();
        assert!(next > first);
        let again = core_id(&slot, "target");
        assert_ne!(again, id, "the next shim's nodes carry no old id");
        assert_eq!(slot.node_epoch(again), Some(next));
    }

    // -- why a node is stale (P2.3.7) ---------------------------------------

    fn cause(slot: &TreeSlot, id: u32, expected: u32) -> Vec<&'static str> {
        slot.stale_cause(id, expected).labels().collect()
    }

    #[test]
    fn a_stale_node_names_the_change_that_moved_it_past_the_expected_epoch() {
        let mut slot = TreeSlot::default();
        let first = slot.latch(read(&base())).unwrap();
        let id = core_id(&slot, "target");
        assert!(cause(&slot, id, first).is_empty(), "as observed: no cause");
        assert_eq!(
            cause(&slot, id, first - 1),
            ["inserted"],
            "it arrived after"
        );

        // A move: geometry, and only for an expected epoch before it.
        let moved = slot.latch(read(&target_at(5, false))).unwrap();
        assert_eq!(cause(&slot, id, first), ["geometry"]);
        assert!(cause(&slot, id, moved).is_empty());

        // A frame moves nothing, so the cause stays the move's.
        slot.bump(EpochCause::Frame).unwrap();
        assert_eq!(cause(&slot, id, first), ["geometry"]);

        // Only the last change is named: moved, then hidden in place.
        let mut t = target_at(5, false);
        t.nodes.get_mut(&3).unwrap().states = vec![NodeState::Hidden as u32];
        let disabled = slot.latch(read(&t)).unwrap();
        assert_eq!(cause(&slot, id, first), ["enabled_visible"]);
        assert_eq!(cause(&slot, id, moved), ["enabled_visible"]);

        // The view's layout moves every node, and names itself beside.
        slot.bump(EpochCause::Geometry).unwrap();
        assert_eq!(cause(&slot, id, disabled), ["layout"]);
        assert_eq!(cause(&slot, id, first), ["enabled_visible", "layout"]);

        // In transition, whatever its epoch.
        let now = slot.latch(read(&target_at(9, true))).unwrap();
        assert_eq!(cause(&slot, id, now), ["in_transition"]);

        // Gone: removed from the tree, or no tree at all.
        let mut t = base();
        t.nodes.remove(&3);
        t.nodes.get_mut(&2).unwrap().children = vec![4, 5];
        slot.latch(read(&t)).unwrap();
        assert_eq!(cause(&slot, id, now), ["gone"]);
        slot.clear();
        assert_eq!(cause(&slot, id, 0), ["gone"]);
        assert_eq!(
            Moved::default()
                .unpointable()
                .unfocused()
                .labels()
                .collect::<Vec<_>>(),
            ["no_point", "not_focused"]
        );
    }

    // -- nodes in transition (P2.3.4) --------------------------------------

    /// The base tree with the target at `x`, in transition or not.
    fn target_at(x: i32, moving: bool) -> Tree {
        let mut t = base();
        let target = t.nodes.get_mut(&3).unwrap();
        target.bounds.as_mut().unwrap().x = x;
        if moving {
            target.states = vec![NodeState::InTransition as u32];
        }
        t
    }

    #[test]
    fn a_node_in_transition_names_when_it_is_expected_to_settle() {
        let mut slot = TreeSlot::default();
        slot.latch(read(&base())).unwrap();
        let id = core_id(&slot, "target");
        assert_eq!(slot.settle_epoch(id), None, "still: no transition");

        // The first transition the view sees: nothing measured, so the
        // estimate is the view's next epoch, and it follows the counter.
        let began = slot.latch(read(&target_at(5, true))).unwrap();
        assert_eq!(slot.settle_epoch(id), Some(began + 1));
        for _ in 0..3 {
            slot.bump(EpochCause::Frame).unwrap();
        }
        assert_eq!(slot.settle_epoch(id), Some(slot.epoch() + 1));
        // Still moving at the next push: the transition keeps its start.
        slot.latch(read(&target_at(10, true))).unwrap();
        assert_eq!(slot.settle_epoch(id), Some(slot.epoch() + 1));
        let settled = slot.latch(read(&target_at(15, false))).unwrap();
        assert_eq!(slot.settle_epoch(id), None, "settled");
        let span = settled - began;

        // The next one is expected one measured span after it begins.
        let again = slot.latch(read(&target_at(20, true))).unwrap();
        assert_eq!(slot.settle_epoch(id), Some(again + span));
        let counts = slot.invalidation_counts();
        assert_eq!((counts.transitions, counts.settled), (2, 1));
        // A sibling that starts moving takes the view's last span.
        let mut t = target_at(20, true);
        let sib = t.nodes.get_mut(&4).unwrap();
        sib.bounds.as_mut().unwrap().x += 3;
        sib.states = vec![NodeState::InTransition as u32];
        let sib_began = slot.latch(read(&t)).unwrap();
        assert_eq!(
            slot.settle_epoch(core_id(&slot, "sibling")),
            Some(sib_began + span)
        );
        assert_eq!(
            slot.settle_epoch(id),
            Some(again + span),
            "its own start kept"
        );
    }

    #[test]
    fn entering_or_leaving_transition_moves_no_node_epoch() {
        // The state is not on PRD Doc 2 §7's list: the comparison refuses a
        // node in transition by the state, so its epoch needs no move.
        let mut slot = TreeSlot::default();
        let first = slot.latch(read(&base())).unwrap();
        let id = core_id(&slot, "target");
        slot.latch(read(&target_at(0, true))).unwrap();
        assert_eq!(slot.node_epoch(id), Some(first));
        slot.latch(read(&target_at(0, false))).unwrap();
        assert_eq!(slot.node_epoch(id), Some(first));
        assert_eq!(slot.settle_epoch(id), None);
    }

    fn span_of(slot: &TreeSlot, id: u32) -> Option<u32> {
        slot.current.as_ref()?.span(id)
    }

    #[test]
    fn a_removed_node_takes_its_transition_and_its_span_with_it() {
        let mut slot = TreeSlot::default();
        slot.latch(read(&target_at(0, true))).unwrap();
        let id = core_id(&slot, "target");
        slot.latch(read(&target_at(0, false))).unwrap();
        assert!(span_of(&slot, id).is_some());
        let mut gone = base();
        gone.nodes.remove(&3);
        gone.nodes.get_mut(&2).unwrap().children = vec![4, 5];
        slot.latch(read(&gone)).unwrap();
        assert_eq!(slot.settle_epoch(id), None);
        assert!(
            span_of(&slot, id).is_none(),
            "no span kept for a node the tree lost"
        );
        slot.clear();
        assert_eq!(span_of(&slot, id), None);
    }
}
