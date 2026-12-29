// SPDX-License-Identifier: MPL-2.0
//! **What a `node:` grant reaches** (P2.2.6, issue #161): one node of the
//! realm view's semantic tree and its subtree, turned into the three things
//! the chokepoint judges a use against.
//!
//! | Use | Judged against | Outside the subtree |
//! |---|---|---|
//! | `capture_frame` | [`NodeScope::rects`] | every pixel replaced by [`crate::capture::REDACTED_XRGB8888`] |
//! | `observe_tree` | the subtree itself (`semantic::delta::scoped`) | not served, whole or as a delta |
//! | pointer `move` | [`NodeScope::covers_point`] | refused `not_granted`, nothing delivered |
//! | pointer `button`, `scroll` | the point this grant last moved to | refused `not_granted`, nothing delivered |
//! | text `type` | [`NodeScope::holds_focus`] | refused `not_granted`, nothing delivered |
//!
//! # Coordinates
//!
//! A tree's bounds are in the surface's **buffer** coordinates, and served
//! that way (`docs/protocol/12-semantic-nodes.md`). A capture and an actuation
//! are in **realm-view** coordinates. The one translation between them is the
//! surface's placement in the view, [`crate::view::ViewGeometry::place`], which
//! the compositor draws with and the input router maps a pointer with: so the
//! rectangle this module computes for a node is the rectangle the compositor
//! drew the node's pixels into and the rectangle a pointer event lands in the
//! node through. Each node's bounds are clipped to the surface first, then to
//! the view, so a node whose bounds claim more than its surface reaches
//! nothing the surface does not cover: not the trusted band, not the
//! letterbox, never another realm.
//!
//! # What "the subtree" is, at a use
//!
//! Read from the view's tree **at the use**, never remembered from the grant:
//! a node that moves takes the grant with it, a child that appears is
//! covered from the tree it appears in, and a node that the core can no longer
//! tell is the same element is invalidated (P2.2.1) and is in no later tree.
//! Its id is never reissued within the view, so such a grant covers nothing,
//! ever again: an empty [`NodeScope`], which redacts every pixel and refuses
//! every actuation. That is the fail-closed reading plan C8 asks for: a
//! re-identification wrong in the widening direction would be authority
//! redirection, so an identity the core is unsure of ends the grant's reach
//! rather than guessing at it.
//!
//! # What this does not promise
//!
//! - **It is as true as the app's tree.** The bounds and the focus are the
//!   app's own statement through its shim. A node whose bounds understate
//!   what it draws is redacted down to them; a node whose bounds overstate it
//!   uncovers the pixels the app drew there, which are the app's own. No app
//!   can widen a grant past its own surface.
//! - **Overlap is the app's drawing.** Another element the app draws inside
//!   the granted rectangles (a popup, an overlapping sibling) is visible
//!   there and a pointer there reaches it. The rectangles are where the
//!   granted elements are, not a mask of their pixels.
//! - **The bounds are the last tree's, and a capture waits for them.** An
//!   app's pixels can be newer than its tree. A capture is cut from the bounds
//!   only where nothing was drawn since the shim said they fit the pixels
//!   ([`crate::scene::Scene::drawn_since_described`]) and is redacted
//!   elsewhere (GHSA-mfwp-6fhv-hw52). A pointer has no such wait: it lands
//!   where the last tree has the element.
//! - **Focus is as of the last tree the app pushed.** Text is admitted when
//!   the tree's one focused node is in the subtree; if the app moved focus
//!   since its last push, the text lands where focus is now. The window is
//!   one tree push, and an app that keeps its tree current keeps it shut.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeState};
use vitrin_protocol::tree::{Bounds, Tree};

use crate::capture::ViewRect;
use crate::grants::NodeSelector;
use crate::scene::DamageRect;

use super::runs::is_run;

/// Where a realm's surface sits in its view: the view pixel its buffer's
/// `(0, 0)` lands on, and its size in buffer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlacedSurface {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

/// What judging a use needs of one tree, worked out once for that tree: every
/// node's subtree as one range of a preorder, the bounds in the same order,
/// the tree's one focused node, and which nodes share a source key.
///
/// It is built where the tree is prepared, off the event loop, and lives and
/// goes with that tree ([`crate::semantic::TreeSlot::index`]), so it is never
/// an index of another one. Without it every use under a `node:` grant walked
/// the subtree and scanned the whole tree for focus, and a refused use spends
/// no token, so one client could make the core do that without end
/// (GHSA-27vv-7chx-fj7h).
#[derive(Debug, Default)]
pub(crate) struct TreeIndex {
    /// Every node's bounds, in preorder.
    bounds: Vec<Option<Bounds>>,
    /// Each node's subtree, by id: the range of `bounds` that starts at the
    /// node itself.
    subtrees: HashMap<u32, Range<usize>>,
    focus: Option<u32>,
    /// The nodes whose source key another node of the tree carries too.
    shared_keys: HashSet<u32>,
}

impl TreeIndex {
    pub fn of(tree: &Tree) -> Self {
        enum Step {
            Enter(u32),
            Leave(u32, usize),
        }
        let mut bounds = Vec::with_capacity(tree.nodes.len());
        let mut subtrees = HashMap::with_capacity(tree.nodes.len());
        let mut steps = vec![Step::Enter(tree.root)];
        while let Some(step) = steps.pop() {
            match step {
                Step::Enter(id) => {
                    // Absent only for the empty tree's root, 0: the reader
                    // refuses a tree that names a child it does not hold.
                    let Some(node) = tree.nodes.get(&id) else {
                        continue;
                    };
                    steps.push(Step::Leave(id, bounds.len()));
                    bounds.push(node.bounds);
                    steps.extend(node.children.iter().rev().map(|&c| Step::Enter(c)));
                }
                Step::Leave(id, start) => {
                    subtrees.insert(id, start..bounds.len());
                }
            }
        }
        let focused = NodeState::Focused as u32;
        let mut holders = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.states.contains(&focused))
            .map(|(&id, _)| id);
        let focus = match (holders.next(), holders.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        };
        let mut keys: HashMap<&[u8], u32> = HashMap::new();
        let mut shared_keys = HashSet::new();
        for (&id, node) in &tree.nodes {
            let Some(key) = node.properties.get(&(NodeProperty::SourceKey as u32)) else {
                continue;
            };
            if let Some(first) = keys.insert(key, id) {
                shared_keys.extend([first, id]);
            }
        }
        Self {
            bounds,
            subtrees,
            focus,
            shared_keys,
        }
    }

    /// The tree's one focused node. No focused node, or more than one (a tree
    /// that states focus twice states it nowhere the core can trust), is
    /// `None`.
    pub fn focus(&self) -> Option<u32> {
        self.focus
    }

    /// Whether another node of the tree carries `node`'s source key: a key on
    /// two records names neither (`docs/protocol/12-semantic-nodes.md`).
    pub fn shares_its_key(&self, node: u32) -> bool {
        self.shared_keys.contains(&node)
    }
}

/// Whether every node of either tree is in the other, nested alike and with
/// the same bounds: whether every `node:` grant covers in `new` what it covered
/// in `old`. Focus is no part of it, and neither is a run of a long text
/// ([`is_run`]), which covers nothing: typing splits one now and then, and that
/// moves no element.
pub(super) fn same_places(old: &Tree, new: &Tree) -> bool {
    fn places(tree: &Tree) -> impl Iterator<Item = (u32, Option<Bounds>, Vec<u32>)> + '_ {
        let element = |id: &u32| tree.nodes.get(id).is_some_and(|n| !is_run(n));
        tree.nodes
            .iter()
            .filter(|(_, n)| !is_run(n))
            .map(move |(&id, n)| {
                let children = n.children.iter().copied().filter(element);
                (id, n.bounds, children.collect())
            })
    }
    old.root == new.root && places(old).eq(places(new))
}

/// One `node:` grant's reach in one view, at one use.
#[derive(Debug, Clone)]
pub(crate) struct NodeScope<'a> {
    /// The view's tree now, `None` when it holds none.
    index: Option<&'a TreeIndex>,
    /// The granted subtree; empty when the node is not in the tree.
    subtree: Range<usize>,
    surface: Option<PlacedSurface>,
    view: (u32, u32),
}

impl<'a> NodeScope<'a> {
    /// The reach of `node` in the tree `index` describes, with the surface at
    /// `surface` in a `view`-sized view. Covers nothing when the node is not
    /// in the tree or no surface is placed.
    pub fn of(
        index: Option<&'a TreeIndex>,
        node: NodeSelector,
        surface: Option<PlacedSurface>,
        view: (u32, u32),
    ) -> Self {
        let subtree = index
            .and_then(|i| i.subtrees.get(&node.id()))
            .cloned()
            .unwrap_or_default();
        Self {
            index,
            subtree,
            surface,
            view,
        }
    }

    fn bounds(&self) -> impl Iterator<Item = Bounds> + 'a {
        let all = self.index.map_or(&[][..], |i| &i.bounds);
        all[self.subtree.clone()].iter().copied().flatten()
    }

    /// The view rectangles the subtree's nodes are drawn into: what a
    /// capture keeps. Empty when the grant reaches nothing.
    pub fn rects(&self) -> Vec<ViewRect> {
        let Some(surface) = self.surface else {
            return Vec::new();
        };
        self.bounds()
            .filter_map(|b| to_view(b, surface, self.view))
            .collect()
    }

    /// `damage`, in surface coordinates as a node's bounds are, as the view
    /// rectangles it was drawn into: placed and clipped as [`Self::rects`]
    /// are, so the two name the same pixels.
    pub fn drawn_into(&self, damage: &[DamageRect]) -> Vec<ViewRect> {
        let Some(surface) = self.surface else {
            return Vec::new();
        };
        let bounds = |d: &DamageRect| Bounds {
            x: d.x,
            y: d.y,
            width: d.width.max(0) as u32,
            height: d.height.max(0) as u32,
        };
        damage
            .iter()
            .filter_map(|d| to_view(bounds(d), surface, self.view))
            .collect()
    }

    /// Whether view point `(x, y)` lies on a node of the subtree: in one of
    /// [`Self::rects`], decided in buffer coordinates so that a use builds
    /// none of them.
    pub fn covers_point(&self, x: f64, y: f64) -> bool {
        let Some(surface) = self.surface else {
            return false;
        };
        let within = |v: f64, lo: f64, len: u32| v >= lo && v < lo + f64::from(len);
        // On the surface and in the view, `to_view`'s two clips...
        let (bx, by) = (x - surface.x as f64, y - surface.y as f64);
        within(x, 0.0, self.view.0)
            && within(y, 0.0, self.view.1)
            && within(bx, 0.0, surface.width)
            && within(by, 0.0, surface.height)
            // ...and on a node.
            && self.bounds().any(|b| {
                within(bx, f64::from(b.x), b.width) && within(by, f64::from(b.y), b.height)
            })
    }

    /// Whether `node` is in the subtree.
    pub fn holds(&self, node: u32) -> bool {
        self.index
            .and_then(|i| i.subtrees.get(&node))
            .is_some_and(|at| self.subtree.contains(&at.start))
    }

    /// Whether the tree's one focused node ([`TreeIndex::focus`]) is in the
    /// subtree.
    pub fn holds_focus(&self) -> bool {
        self.index
            .and_then(TreeIndex::focus)
            .is_some_and(|id| self.holds(id))
    }
}

/// Where node `id` of `tree` is drawn in the view (P2.3.2): its bounds placed
/// and clipped exactly as a `node:` grant's rectangles are, so the point a
/// node-addressed click lands on is a point that grant would cover. `None`
/// when the node is not in `tree`, has no bounds, or no part of them is on
/// the surface and in the view.
pub(crate) fn node_rect(
    tree: &Tree,
    id: u32,
    surface: Option<PlacedSurface>,
    view: (u32, u32),
) -> Option<ViewRect> {
    to_view(tree.nodes.get(&id)?.bounds?, surface?, view)
}

/// `bounds`, buffer pixels of `surface`, as a view rectangle: clipped to the
/// surface, translated by its placement, clipped to the view. `None` when
/// nothing is left.
fn to_view(bounds: Bounds, surface: PlacedSurface, view: (u32, u32)) -> Option<ViewRect> {
    let clip =
        |lo: i64, len: u32, max: i64| (lo.clamp(0, max), (lo + i64::from(len)).clamp(0, max));
    let (x0, x1) = clip(i64::from(bounds.x), bounds.width, i64::from(surface.width));
    let (y0, y1) = clip(
        i64::from(bounds.y),
        bounds.height,
        i64::from(surface.height),
    );
    let (vx0, vx1) = (
        (surface.x + x0).clamp(0, i64::from(view.0)),
        (surface.x + x1).clamp(0, i64::from(view.0)),
    );
    let (vy0, vy1) = (
        (surface.y + y0).clamp(0, i64::from(view.1)),
        (surface.y + y1).clamp(0, i64::from(view.1)),
    );
    (vx1 > vx0 && vy1 > vy0).then(|| ViewRect {
        x: vx0 as u32,
        y: vy0 as u32,
        width: (vx1 - vx0) as u32,
        height: (vy1 - vy0) as u32,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use vitrin_protocol::tree::Node;

    use super::*;

    fn node(bounds: Option<(i32, i32, u32, u32)>, children: &[u32], focused: bool) -> Node {
        Node {
            role: 0,
            bounds: bounds.map(|(x, y, width, height)| Bounds {
                x,
                y,
                width,
                height,
            }),
            states: if focused {
                vec![NodeState::Focused as u32]
            } else {
                Vec::new()
            },
            children: children.to_vec(),
            properties: BTreeMap::new(),
        }
    }

    /// A window (1) holding a toolbar (2, with button 3) and a field (4).
    fn window(focus: Option<u32>) -> Tree {
        let f = |id| focus == Some(id);
        Tree {
            root: 1,
            nodes: BTreeMap::from([
                (1, node(Some((0, 0, 200, 100)), &[2, 4], f(1))),
                (2, node(Some((0, 0, 200, 20)), &[3], f(2))),
                (3, node(Some((10, 2, 30, 16)), &[], f(3))),
                (4, node(Some((0, 40, 200, 30)), &[], f(4))),
            ]),
        }
    }

    fn sel(id: u32) -> NodeSelector {
        NodeSelector::parse(&format!("node:{id}")).unwrap()
    }

    const AT: PlacedSurface = PlacedSurface {
        x: 100,
        y: 58,
        width: 200,
        height: 100,
    };

    #[test]
    fn a_subtrees_rects_are_its_nodes_bounds_placed_in_the_view() {
        let index = TreeIndex::of(&window(None));
        let scope = NodeScope::of(Some(&index), sel(2), Some(AT), (400, 216));
        assert_eq!(
            scope.rects(),
            [
                ViewRect {
                    x: 100,
                    y: 58,
                    width: 200,
                    height: 20
                },
                ViewRect {
                    x: 110,
                    y: 60,
                    width: 30,
                    height: 16
                },
            ]
        );
        assert!(scope.covers_point(110.0, 60.0));
        assert!(scope.covers_point(299.5, 77.9));
        assert!(
            !scope.covers_point(110.0, 78.0),
            "the field below is not the toolbar's"
        );
        assert!(
            !scope.covers_point(99.9, 60.0),
            "left of the surface is the letterbox"
        );
    }

    /// Whether the tree puts any element elsewhere, which ends what the pixels
    /// are described by. A run of a long text (P2.2.9) is no element.
    #[test]
    fn a_run_that_comes_or_goes_moves_no_place() {
        let with_runs = |texts: &[&str]| {
            let mut t = window(None);
            for (id, text) in (5..).zip(texts) {
                t.nodes
                    .insert(id, crate::semantic::runs::tests::run(Some(text)));
                t.nodes.get_mut(&4).unwrap().children.push(id);
            }
            t
        };
        let plain = window(None);
        assert!(same_places(&plain, &window(Some(4))), "focus is no place");
        assert!(same_places(&plain, &with_runs(&["one", "two"])));
        assert!(same_places(&with_runs(&["one"]), &with_runs(&["o", "ne"])));

        let mut lined = with_runs(&["one"]);
        lined.nodes.get_mut(&5).unwrap().bounds = Some(Bounds {
            x: 0,
            y: 40,
            width: 9,
            height: 9,
        });
        assert!(
            !same_places(&with_runs(&["one"]), &lined),
            "a line the app gives bounds is an element"
        );
        let mut moved = with_runs(&["one"]);
        moved.nodes.get_mut(&4).unwrap().bounds.as_mut().unwrap().y += 1;
        assert!(!same_places(&with_runs(&["one"]), &moved));
        let mut nested = plain.clone();
        nested.nodes.get_mut(&1).unwrap().children = vec![2];
        nested.nodes.get_mut(&2).unwrap().children = vec![3, 4];
        assert!(!same_places(&plain, &nested));
        let mut gone = plain.clone();
        gone.nodes.get_mut(&1).unwrap().children = vec![2];
        gone.nodes.remove(&4);
        assert!(!same_places(&plain, &gone) && !same_places(&gone, &plain));
        assert!(same_places(&Tree::empty(), &Tree::empty()));
    }

    /// A `node:` grant on a text field holds the runs of its text, and they
    /// widen it by nothing.
    #[test]
    fn a_run_is_in_its_fields_subtree_and_covers_nothing() {
        let mut t = window(None);
        t.nodes
            .insert(5, crate::semantic::runs::tests::run(Some("one")));
        t.nodes.get_mut(&4).unwrap().children.push(5);
        let index = TreeIndex::of(&t);
        let on = |id| NodeScope::of(Some(&index), sel(id), Some(AT), (400, 216));
        assert!(on(4).holds(5) && !on(3).holds(5));
        assert_eq!(on(4).rects().len(), 1);
        assert!(on(5).rects().is_empty());
    }

    #[test]
    fn a_node_that_is_gone_covers_nothing() {
        for tree in [None, Some(Tree::empty()), Some(window(Some(4)))] {
            let index = tree.as_ref().map(TreeIndex::of);
            let scope = NodeScope::of(index.as_ref(), sel(9), Some(AT), (400, 216));
            assert!(scope.rects().is_empty());
            assert!(!scope.holds(9) && !scope.holds(1));
            assert!(!scope.covers_point(150.0, 100.0));
            assert!(!scope.holds_focus());
        }
        // ...and so does any node, with no surface to place its bounds on.
        let index = TreeIndex::of(&window(None));
        let unplaced = NodeScope::of(Some(&index), sel(1), None, (400, 216));
        assert!(unplaced.rects().is_empty());
        assert!(!unplaced.covers_point(150.0, 100.0));
    }

    #[test]
    fn bounds_past_the_surface_reach_only_the_surface() {
        let mut tree = window(None);
        tree.nodes.get_mut(&3).unwrap().bounds = Some(Bounds {
            x: -1000,
            y: -1000,
            width: 5000,
            height: 5000,
        });
        let index = TreeIndex::of(&tree);
        let scope = NodeScope::of(Some(&index), sel(3), Some(AT), (400, 216));
        assert_eq!(
            scope.rects(),
            [ViewRect {
                x: 100,
                y: 58,
                width: 200,
                height: 100
            }]
        );
        assert!(
            !scope.covers_point(50.0, 10.0),
            "the band and the letterbox are not the app's"
        );
    }

    /// The index answers what walking the tree answers: which nodes a subtree
    /// holds, and which view points its rectangles cover, with bounds that
    /// leave the surface and a surface that leaves the view.
    #[test]
    fn the_index_agrees_with_a_walk_of_the_tree() {
        let mut tree = window(Some(3));
        tree.nodes.get_mut(&2).unwrap().bounds = Some(Bounds {
            x: -30,
            y: 90,
            width: 90,
            height: 60,
        });
        tree.nodes.get_mut(&4).unwrap().bounds = None;
        let index = TreeIndex::of(&tree);
        let hanging = PlacedSurface {
            x: -10,
            y: 150,
            ..AT
        };
        for surface in [AT, hanging] {
            for granted in 1..=4 {
                let scope = NodeScope::of(Some(&index), sel(granted), Some(surface), (400, 216));
                let walked = sel(granted).subtree(&tree);
                for id in 0..=5 {
                    assert_eq!(
                        scope.holds(id),
                        walked.contains(&id),
                        "{granted} holds {id}"
                    );
                }
                let rects = scope.rects();
                for y in (-8..440).map(|y| f64::from(y) / 2.0) {
                    for x in (-8..810).map(|x| f64::from(x) / 2.0) {
                        assert_eq!(
                            scope.covers_point(x, y),
                            rects.iter().any(|r| r.contains(x, y)),
                            "node {granted} at ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn focus_is_held_only_by_the_trees_one_focused_node() {
        let at = |focus, granted| {
            let index = TreeIndex::of(&window(focus));
            NodeScope::of(Some(&index), sel(granted), Some(AT), (400, 216)).holds_focus()
        };
        assert!(at(Some(3), 2), "a descendant's focus is the subtree's");
        assert!(at(Some(4), 4));
        assert!(!at(Some(4), 2), "a sibling's focus is not");
        assert!(!at(Some(1), 2), "an ancestor's focus is not");
        assert!(!at(None, 1), "no focused node: nowhere to type");
        let mut twice = window(Some(3));
        twice.nodes.get_mut(&4).unwrap().states = vec![NodeState::Focused as u32];
        let index = TreeIndex::of(&twice);
        let scope = NodeScope::of(Some(&index), sel(1), Some(AT), (400, 216));
        assert!(!scope.holds_focus(), "focus stated twice is stated nowhere");
    }
}
