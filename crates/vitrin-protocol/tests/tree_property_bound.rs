// SPDX-License-Identifier: Apache-2.0
//! The bound on a whole tree's properties (GHSA-xw4h-mw8h-qx9r): held at
//! exactly its value by every way a tree comes into being.

use std::collections::BTreeMap;

use vitrin_protocol::generated::vitrin_view::NodeRole;
use vitrin_protocol::tree::{Delta, Node, Op, Patch, Tree, TreeError, MAX_PROPERTIES};
use vitrin_protocol::tree::{MAX_PAYLOAD_BYTES, MAX_TREE_PROPERTIES};

/// A flat tree whose nodes hold `count` empty properties between them.
fn tree_with(count: usize) -> Tree {
    let node = |properties: usize| Node {
        role: NodeRole::Label.to_wire(),
        properties: (0..properties as u32)
            .map(|k| (100_000 + k, Vec::new()))
            .collect(),
        ..Node::default()
    };
    let full = count / MAX_PROPERTIES;
    let mut nodes: BTreeMap<u32, Node> = (2..2 + full as u32)
        .map(|id| (id, node(MAX_PROPERTIES)))
        .collect();
    let mut root = node(count % MAX_PROPERTIES);
    root.children = nodes.keys().copied().collect();
    nodes.insert(1, root);
    Tree { root: 1, nodes }
}

#[test]
fn a_tree_at_the_bound_reads_and_one_property_more_does_not() {
    let at = tree_with(MAX_TREE_PROPERTIES);
    assert_eq!(at.validate(), Ok(()));
    assert_eq!(Tree::decode(&at.encode()).as_ref(), Ok(&at));

    let over = tree_with(MAX_TREE_PROPERTIES + 1);
    let bytes = over.encode();
    assert!(
        bytes.len() < MAX_PAYLOAD_BYTES,
        "no other bound may refuse it"
    );
    assert_eq!(Tree::decode(&bytes), Err(TreeError::TooManyProperties));
    assert_eq!(over.validate(), Err(TreeError::TooManyProperties));
}

#[test]
fn a_delta_cannot_carry_a_tree_past_the_bound() {
    let base = tree_with(MAX_TREE_PROPERTIES);
    let delta = Delta {
        base_version: 1,
        version: 2,
        root: 1,
        ops: vec![Op::Patch {
            id: 1,
            patch: Patch {
                set: BTreeMap::from([(1, b"one more".to_vec())]),
                ..Patch::default()
            },
        }],
    };
    assert_eq!(delta.apply(&base, 1), Err(TreeError::TooManyProperties));
}
