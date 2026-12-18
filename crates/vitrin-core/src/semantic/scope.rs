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
//! - **Focus is as of the last tree the app pushed.** Text is admitted when
//!   the tree's one focused node is in the subtree; if the app moved focus
//!   since its last push, the text lands where focus is now. The window is
//!   one tree push, and an app that keeps its tree current keeps it shut.

use vitrin_protocol::generated::vitrin_view::NodeState;
use vitrin_protocol::tree::{Bounds, Tree};

use crate::capture::ViewRect;
use crate::grants::NodeSelector;

/// Where a realm's surface sits in its view: the view pixel its buffer's
/// `(0, 0)` lands on, and its size in buffer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlacedSurface {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

/// One `node:` grant's reach in one view, at one use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NodeScope {
    rects: Vec<ViewRect>,
    focused_inside: bool,
}

impl NodeScope {
    /// The reach of `node` in `tree` (the view's tree now, `None` when it
    /// holds none), with the surface at `surface` in a `view`-sized view.
    /// Empty, covering nothing, when the node is not in the tree or no
    /// surface is placed.
    pub fn of(
        tree: Option<&Tree>,
        node: NodeSelector,
        surface: Option<PlacedSurface>,
        view: (u32, u32),
    ) -> Self {
        let Some(tree) = tree else {
            return Self::default();
        };
        let ids = node.subtree(tree);
        let rects = match surface {
            Some(surface) => ids
                .iter()
                .filter_map(|id| tree.nodes[id].bounds)
                .filter_map(|b| to_view(b, surface, view))
                .collect(),
            None => Vec::new(),
        };
        let focused = NodeState::Focused as u32;
        let mut holders = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.states.contains(&focused))
            .map(|(&id, _)| id);
        let focused_inside = match (holders.next(), holders.next()) {
            (Some(only), None) => ids.contains(&only),
            _ => false,
        };
        Self {
            rects,
            focused_inside,
        }
    }

    /// The view rectangles the subtree's nodes are drawn into: what a
    /// capture keeps. Empty when the grant reaches nothing.
    pub fn rects(&self) -> &[ViewRect] {
        &self.rects
    }

    /// Whether view point `(x, y)` lies on a node of the subtree.
    pub fn covers_point(&self, x: f64, y: f64) -> bool {
        self.rects.iter().any(|r| r.contains(x, y))
    }

    /// Whether the tree has exactly one focused node and it is in the
    /// subtree. No focused node, or more than one (a tree that states focus
    /// twice states it nowhere the core can trust), is `false`.
    pub fn holds_focus(&self) -> bool {
        self.focused_inside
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
        let scope = NodeScope::of(Some(&window(None)), sel(2), Some(AT), (400, 216));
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

    #[test]
    fn a_node_that_is_gone_covers_nothing() {
        for tree in [None, Some(Tree::empty()), Some(window(Some(4)))] {
            let scope = NodeScope::of(tree.as_ref(), sel(9), Some(AT), (400, 216));
            assert_eq!(scope, NodeScope::default());
            assert!(!scope.covers_point(150.0, 100.0));
            assert!(!scope.holds_focus());
        }
        // ...and so does any node, with no surface to place its bounds on.
        let unplaced = NodeScope::of(Some(&window(None)), sel(1), None, (400, 216));
        assert!(unplaced.rects().is_empty());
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
        let scope = NodeScope::of(Some(&tree), sel(3), Some(AT), (400, 216));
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

    #[test]
    fn focus_is_held_only_by_the_trees_one_focused_node() {
        let at = |focus, granted| {
            NodeScope::of(Some(&window(focus)), sel(granted), Some(AT), (400, 216)).holds_focus()
        };
        assert!(at(Some(3), 2), "a descendant's focus is the subtree's");
        assert!(at(Some(4), 4));
        assert!(!at(Some(4), 2), "a sibling's focus is not");
        assert!(!at(Some(1), 2), "an ancestor's focus is not");
        assert!(!at(None, 1), "no focused node: nowhere to type");
        let mut twice = window(Some(3));
        twice.nodes.get_mut(&4).unwrap().states = vec![NodeState::Focused as u32];
        let scope = NodeScope::of(Some(&twice), sel(1), Some(AT), (400, 216));
        assert!(!scope.holds_focus(), "focus stated twice is stated nowhere");
    }
}
