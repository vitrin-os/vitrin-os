// SPDX-License-Identifier: Apache-2.0
//! The list page (`--rows N`): N contacts, of which only those in view are
//! drawn, and the answer to being asked for the others (P2.5.7).
//!
//! This is what a virtualized list is to an agent. Each pass builds widgets
//! for the rows the scroll offset shows and for no others, so the tree has
//! some ten nodes for ten thousand rows. The tree says as much: the list
//! gives its total (`size_of_set`) and each row its place (`position_in_set`,
//! from 0), and an agent sees what is missing.
//!
//! The app has all the rows as data all the same. When the shim asks
//! (`rows_requested`), [`List::answer`] writes the range asked for as a tree of
//! its own, from that data: no pass runs, nothing is drawn, and the scroll
//! offset stays. A row has the same `source_key` there as in the window's own
//! tree, because both are its egui id, which is made of its place alone.

use std::collections::BTreeMap;

use egui::accesskit::{self, Role};
use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};
use vitrin_protocol::tree::{Node, Tree};

use crate::tree::source_key;

const ROW_HEIGHT: f32 = 24.0;

pub struct List {
    total: u32,
    /// The key the list had in the last tree: what an ask names it by.
    key: Option<Vec<u8>>,
}

fn row_id(place: u32) -> egui::Id {
    egui::Id::new(("contact", place))
}

fn row_name(place: u32) -> String {
    format!("Contact {place}")
}

fn bounds(rect: egui::Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: rect.min.x.into(),
        y0: rect.min.y.into(),
        x1: rect.max.x.into(),
        y1: rect.max.y.into(),
    }
}

impl List {
    pub fn new(total: u32) -> Self {
        Self { total, key: None }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
            ui.heading("Contacts");
            ui.add_space(8.0);
            ui.scope(|ui| {
                // The box the rows are seen in. egui gives a scroll area no
                // role, and an agent that turns the wheel has to know where
                // the rows are cut off.
                ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                    node.set_role(Role::ScrollView);
                    node.set_bounds(bounds(ui.max_rect()));
                });
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show_viewport(ui, |ui, viewport| self.rows(ui, viewport));
            });
        });
    }

    /// The rows `viewport` shows of the list.
    fn rows(&mut self, ui: &mut egui::Ui, viewport: egui::Rect) {
        ui.set_height(ROW_HEIGHT * self.total as f32);
        let list = ui.unique_id();
        self.key = Some(source_key(list.accesskit_id()));
        ui.ctx().accesskit_node_builder(list, |node| {
            node.set_role(Role::List);
            node.set_label("Contacts");
            node.set_size_of_set(self.total as usize);
            node.set_bounds(bounds(ui.clip_rect()));
        });
        let all = ui.max_rect();
        let first = (viewport.min.y / ROW_HEIGHT).floor() as u32;
        let end = (viewport.max.y / ROW_HEIGHT).ceil() as u32;
        for place in first..end.min(self.total) {
            let rect = egui::Rect::from_min_size(
                all.min + egui::vec2(0.0, ROW_HEIGHT * place as f32),
                egui::vec2(all.width(), ROW_HEIGHT),
            );
            let row = ui.interact(rect, row_id(place), egui::Sense::hover());
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                row_name(place),
                egui::TextStyle::Body.resolve(ui.style()),
                ui.visuals().text_color(),
            );
            ui.ctx().accesskit_node_builder(row.id, |node| {
                node.set_role(Role::ListItem);
                node.set_label(row_name(place));
                node.set_position_in_set(place as usize);
                node.set_bounds(bounds(rect));
            });
        }
    }

    /// What the app hands over when it is asked for `count` rows from `first`
    /// on of the node it called `container`: a tree whose root is the list and
    /// whose children are the rows, or the empty tree for any other node.
    pub fn answer(&self, container: &[u8], first: u32, count: u32) -> Tree {
        if self.key.as_deref() != Some(container) {
            return nothing();
        }
        let node = |role: NodeRole, properties| Node {
            role: role as u32,
            bounds: None, // that is what says "not drawn"
            states: Vec::new(),
            children: Vec::new(),
            properties: BTreeMap::from(properties),
        };
        let number = |n: u32| n.to_le_bytes().to_vec();
        let mut list = node(
            NodeRole::List,
            [
                (NodeProperty::Name as u32, b"Contacts".to_vec()),
                (NodeProperty::SizeOfSet as u32, number(self.total)),
                (NodeProperty::SourceKey as u32, container.to_vec()),
            ],
        );
        let mut nodes = BTreeMap::new();
        for (id, place) in (2..).zip(first..first.saturating_add(count).min(self.total)) {
            list.children.push(id);
            let key = source_key(row_id(place).accesskit_id());
            nodes.insert(
                id,
                node(
                    NodeRole::ListItem,
                    [
                        (NodeProperty::Name as u32, row_name(place).into_bytes()),
                        (NodeProperty::PositionInSet as u32, number(place)),
                        (NodeProperty::SourceKey as u32, key),
                    ],
                ),
            );
        }
        nodes.insert(1, list);
        Tree { root: 1, nodes }
    }
}

/// The answer of an app that does not hand over the rows it is asked for.
pub fn nothing() -> Tree {
    Tree {
        root: 0,
        nodes: BTreeMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::convert;

    fn text(node: &Node) -> String {
        String::from_utf8(node.properties[&(NodeProperty::Name as u32)].clone()).unwrap()
    }

    fn number(node: &Node, property: NodeProperty) -> u32 {
        let value = &node.properties[&(property as u32)];
        u32::from_le_bytes(value.as_slice().try_into().unwrap())
    }

    fn key(node: &Node) -> &[u8] {
        &node.properties[&(NodeProperty::SourceKey as u32)]
    }

    /// The list drawn twice in a 480x320 window (the first pass is where egui
    /// learns its fonts), and the tree of the second pass.
    fn drawn(total: u32) -> (List, Tree) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut list = List::new(total);
        let mut tree = None;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 320.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| list.ui(ui));
            tree = output
                .platform_output
                .accesskit_update
                .as_ref()
                .and_then(convert);
        }
        let tree = tree.expect("egui gives a tree every pass");
        (
            list,
            Tree::decode(&tree.encode()).expect("a strict reader takes it"),
        )
    }

    #[test]
    fn the_tree_has_the_rows_in_view_and_says_how_many_there_are() {
        let (list, tree) = drawn(10_000);
        let lists: Vec<&Node> = tree
            .nodes
            .values()
            .filter(|n| n.role == NodeRole::List as u32)
            .collect();
        assert_eq!(lists.len(), 1);
        assert_eq!(number(lists[0], NodeProperty::SizeOfSet), 10_000);
        assert_eq!(Some(key(lists[0])), list.key.as_deref());
        let rows: Vec<&Node> = lists[0].children.iter().map(|id| &tree.nodes[id]).collect();
        assert!((5..20).contains(&rows.len()), "{} rows", rows.len());
        for (place, row) in (0..).zip(rows) {
            assert_eq!(row.role, NodeRole::ListItem as u32);
            assert_eq!(number(row, NodeProperty::PositionInSet), place);
            assert_eq!(text(row), format!("Contact {place}"));
            assert_eq!(row.bounds.map(|b| b.height), Some(24));
        }
    }

    #[test]
    fn a_range_is_answered_from_the_data_with_the_keys_the_window_uses() {
        let (list, window) = drawn(10_000);
        let key_of_list = list.key.clone().unwrap();
        let tree = list.answer(&key_of_list, 7000, 200);
        let tree = Tree::decode(&tree.encode()).expect("a strict reader takes it");
        let root = &tree.nodes[&tree.root];
        assert_eq!(key(root), key_of_list);
        assert_eq!(number(root, NodeProperty::SizeOfSet), 10_000);
        assert_eq!(root.children.len(), 200);
        for (place, id) in (7000..).zip(&root.children) {
            assert_eq!(number(&tree.nodes[id], NodeProperty::PositionInSet), place);
            assert_eq!(text(&tree.nodes[id]), format!("Contact {place}"));
        }
        assert!(tree.nodes.values().all(|n| n.bounds.is_none()));

        // A row that is on screen now has the same key in both.
        let first = list.answer(&key_of_list, 0, 1);
        let on_screen = window
            .nodes
            .values()
            .find(|n| n.properties.get(&(NodeProperty::PositionInSet as u32)) == Some(&vec![0; 4]))
            .unwrap();
        assert_eq!(key(&first.nodes[&2]), key(on_screen));
    }

    #[test]
    fn the_end_of_the_list_and_another_node_are_told_apart() {
        let (list, _) = drawn(10_000);
        let key = list.key.clone().unwrap();
        let children = |first, count| list.answer(&key, first, count).nodes[&1].children.len();
        assert_eq!(children(9_990, 200), 10);
        assert_eq!(children(10_000, 200), 0);
        assert_eq!(children(u32::MAX - 1, 1), 0);
        assert_eq!(list.answer(b"another", 0, 200), nothing());
        assert_eq!(
            List::new(3).answer(b"", 0, 3),
            nothing(),
            "nothing drawn yet"
        );
        assert!(Tree::decode(&nothing().encode()).is_ok());
    }
}
