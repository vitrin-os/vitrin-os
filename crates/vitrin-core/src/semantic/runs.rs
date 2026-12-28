// SPDX-License-Identifier: MPL-2.0
//! A text longer than one `value` holds (P2.2.9): the core's reading of page
//! 12's "A text over 4096 bytes".
//!
//! A node whose text is over 4,096 bytes carries it as `text_run` children
//! and has no `value` itself. The runs are how a text is carried, not
//! elements an app put on the screen, so what the core works out from a tree
//! has to come out the same whether a text is in a `value` or in runs:
//!
//! - an edit in any run is an edit of the text target ([`same_text`]), and a
//!   text cut at other places is not;
//! - what a user typed names nothing, in runs as in a `value`
//!   ([`super::naming`]);
//! - a run is no place: one that comes or goes moves nothing a `node:` grant
//!   covers ([`super::scope::same_places`]).

use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole};
use vitrin_protocol::tree::{Node, Tree};

/// Whether `node` is a run of its parent's text: a `text_run` with no name,
/// bounds, states or children. A `text_run` that has any of them is an element
/// the app described.
pub(super) fn is_run(node: &Node) -> bool {
    node.role == NodeRole::TextRun.to_wire()
        && node.bounds.is_none()
        && node.states.is_empty()
        && node.children.is_empty()
        && !node.properties.contains_key(&NodeProperty::Name.to_wire())
}

/// A node's text: its `value`, then the `value` of each `text_run` child, in
/// order. Any `text_run` child counts, not only a run ([`is_run`]): an app
/// that describes its text field itself gives the lines of it bounds.
struct Text<'a> {
    pieces: Vec<&'a [u8]>,
    /// The last run has no `value`: the text goes on where the payload stops.
    cut: bool,
}

impl<'a> Text<'a> {
    fn of(tree: &'a Tree, node: &'a Node) -> Self {
        let value = |n: &'a Node| {
            let value = n.properties.get(&NodeProperty::Value.to_wire());
            value.map(Vec::as_slice)
        };
        let run = NodeRole::TextRun.to_wire();
        let runs = node.children.iter().map(|c| &tree.nodes[c]);
        let runs: Vec<&Node> = runs.filter(|n| n.role == run).collect();
        Text {
            pieces: value(node)
                .into_iter()
                .chain(runs.iter().filter_map(|n| value(n)))
                .collect(),
            cut: runs.last().is_some_and(|n| is_run(n) && value(n).is_none()),
        }
    }

    fn len(&self) -> usize {
        self.pieces.iter().map(|p| p.len()).sum()
    }
}

/// Whether `old` and `new` have the same text, wherever each is cut.
pub(super) fn same_text(old_tree: &Tree, old: &Node, new_tree: &Tree, new: &Node) -> bool {
    let (old, new) = (Text::of(old_tree, old), Text::of(new_tree, new));
    old.cut == new.cut
        && (old.pieces == new.pieces
            || old.len() == new.len()
                && old
                    .pieces
                    .iter()
                    .copied()
                    .flatten()
                    .eq(new.pieces.iter().copied().flatten()))
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap;

    use vitrin_protocol::tree::Bounds;

    use super::*;

    /// A run holding `value`, or the mark of a cut text.
    pub fn run(value: Option<&str>) -> Node {
        let mut n = Node {
            role: NodeRole::TextRun.to_wire(),
            ..Node::default()
        };
        if let Some(v) = value {
            n.properties
                .insert(NodeProperty::Value.to_wire(), v.as_bytes().to_vec());
        }
        n
    }

    /// A text input (1) with this `value` and these children (2, 3, ...).
    fn field(value: Option<&str>, children: Vec<Node>) -> Tree {
        let mut input = run(value);
        input.role = NodeRole::MultilineTextInput.to_wire();
        input.children = (2..2 + children.len() as u32).collect();
        let mut nodes = BTreeMap::from([(1, input)]);
        nodes.extend((2..).zip(children));
        Tree { root: 1, nodes }
    }

    fn same(a: &Tree, b: &Tree) -> bool {
        let forth = same_text(a, &a.nodes[&1], b, &b.nodes[&1]);
        assert_eq!(forth, same_text(b, &b.nodes[&1], a, &a.nodes[&1]));
        forth
    }

    #[test]
    fn a_text_is_its_bytes_wherever_it_is_cut() {
        let whole = field(Some("one\ntwo\n"), vec![]);
        let runs = |texts: &[&str]| field(None, texts.iter().map(|t| run(Some(t))).collect());
        assert!(same(&whole, &runs(&["one\n", "two\n"])));
        assert!(same(&runs(&["one\ntwo\n"]), &runs(&["o", "ne\nt", "wo\n"])));
        assert!(!same(&whole, &runs(&["one\n", "twp\n"])), "an edit");
        assert!(!same(&whole, &runs(&["one\n"])), "a run less");
        assert!(!same(&runs(&["a", "b"]), &runs(&["b", "a"])), "the order");
        assert!(same(&field(None, vec![]), &runs(&[])), "no text at all");
    }

    #[test]
    fn a_text_that_goes_on_is_not_the_text_that_ends_there() {
        let ends = field(None, vec![run(Some("one\n"))]);
        let goes_on = field(None, vec![run(Some("one\n")), run(None)]);
        assert!(!same(&ends, &goes_on));
        assert!(same(&goes_on, &goes_on));
    }

    #[test]
    fn an_apps_own_text_runs_are_text_and_places_both() {
        let mut line = run(Some("one\n"));
        line.bounds = Some(Bounds {
            x: 0,
            y: 0,
            width: 9,
            height: 9,
        });
        assert!(!is_run(&line));
        let mut named = run(Some("one\n"));
        named
            .properties
            .insert(NodeProperty::Name.to_wire(), b"one".to_vec());
        assert!(!is_run(&named));
        let mut other = line.clone();
        other
            .properties
            .insert(NodeProperty::Value.to_wire(), b"two\n".to_vec());
        assert!(!same(&field(None, vec![line]), &field(None, vec![other])));
        // What is no text run is no text of the field's.
        let mut button = run(Some("x"));
        button.role = NodeRole::Button.to_wire();
        assert!(same(&field(None, vec![]), &field(None, vec![button])));
    }
}
