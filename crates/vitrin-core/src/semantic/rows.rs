// SPDX-License-Identifier: MPL-2.0
//! **What an app's rows are held to** (P2.5.7, issue #416): the payload of one
//! `vitrin_shim_surface.push_rows`, read, checked against what was asked, and
//! copied out as the payload of one `vitrin_view.rows_ready`.
//!
//! It is a tree in the format every tree has, so [`StagedTree`] checks its
//! envelope and [`super::ReadTree`] its grammar, bounds included: 16 MiB, the
//! node, state and property bounds, and with the nodes the depth. What is left
//! is what makes it rows, and [`ReadRows`] checks that.
//!
//! The rows are never part of the view's tree: nothing here touches a
//! [`super::TreeSlot`], no node of them has an identity the core keeps, and
//! their ids are from a range no tree uses ([`FIRST_ROW_ID`]). So an act cannot
//! name one, and a row that is drawn later is a new node like any other.

use std::io;
use std::os::fd::OwnedFd;

use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};
use vitrin_protocol::tree::{Node, Tree};

use super::identity::relabel;
use super::worker::Job;
use super::{InvalidTree, StagedTree};
use crate::recorder::ObservationDigest;

/// The first id of a node an app handed over without drawing it. The ids below
/// it are the view's trees' ([`super::identity`]).
pub(crate) const FIRST_ROW_ID: u32 = 0x8000_0000;

/// What was asked of the app, which its answer is held to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowsWanted {
    /// The container's source key.
    pub key: Vec<u8>,
    pub first: u32,
    pub count: u32,
}

/// One answer to read.
#[derive(Debug)]
pub(crate) struct ReadRows {
    pub payload: StagedTree,
    pub wanted: RowsWanted,
}

/// An answer that is what was asked for, copied out for the agent.
#[derive(Debug)]
pub(crate) struct HandedRows {
    /// A fresh memfd, sealed as a capture's is.
    pub fd: OwnedFd,
    pub size: u32,
    pub rows: u32,
    /// What reading it cost, in nodes, for the asking grant's
    /// [`super::WalkBudget`].
    pub cost: u32,
    pub digest: ObservationDigest,
}

impl Job for ReadRows {
    /// The outer error is the shim's doing and ends its connection; the inner
    /// one is this process's.
    type Outcome = Result<io::Result<HandedRows>, InvalidTree>;

    fn payload(&self) -> &StagedTree {
        &self.payload
    }

    fn run(self) -> Self::Outcome {
        let cost = self.payload.cost();
        let tree = self.payload.read()?.tree;
        let rows = check(&tree, &self.wanted).map_err(InvalidTree::NotTheRows)?;
        Ok(hand_over(tree, rows, cost))
    }

    fn not_run(why: String) -> Self::Outcome {
        Ok(Err(io::Error::other(why)))
    }
}

/// How many rows `tree` holds, or which rule of `push_rows` it breaks.
fn check(tree: &Tree, wanted: &RowsWanted) -> Result<u32, &'static str> {
    let property =
        |node: &Node, which: NodeProperty| node.properties.get(&which.to_wire()).cloned();
    let Some(root) = tree.nodes.get(&tree.root) else {
        return Err("no_container");
    };
    if property(root, NodeProperty::SourceKey).as_ref() != Some(&wanted.key) {
        return Err("wrong_container");
    }
    for node in tree.nodes.values() {
        if node.bounds.is_some() {
            return Err("bounds");
        }
        if node.states.contains(&NodeState::Synthetic.to_wire()) {
            return Err("synthetic");
        }
    }
    if root.children.len() > wanted.count as usize {
        return Err("too_many_rows");
    }
    for (row, position) in root.children.iter().zip(wanted.first..) {
        let row = &tree.nodes[row];
        if !is_row(row.role) {
            return Err("not_a_row");
        }
        let at = property(row, NodeProperty::PositionInSet);
        if at.as_deref() != Some(&position.to_le_bytes()[..]) {
            return Err("position");
        }
    }
    Ok(root.children.len() as u32)
}

/// The roles a row has (`docs/protocol/12-semantic-nodes.md`).
fn is_row(role: u32) -> bool {
    [
        NodeRole::Row,
        NodeRole::ListItem,
        NodeRole::ListBoxOption,
        NodeRole::TreeItem,
    ]
    .iter()
    .any(|row| row.to_wire() == role)
}

/// `tree` under ids no act can name, in a memfd of its own.
fn hand_over(tree: Tree, rows: u32, cost: u32) -> io::Result<HandedRows> {
    // The nodes are at most 65 536, so the ids do not reach the end of theirs.
    let ids: Vec<u32> = (FIRST_ROW_ID..).take(tree.nodes.len()).collect();
    let bytes = relabel(tree, &ids).encode();
    let digest = ObservationDigest::of(&bytes);
    let fd = crate::capture::sealed_frame_memfd(&bytes)?;
    Ok(HandedRows {
        fd,
        // As many bytes as the payload it was made of, which has a bound.
        size: bytes.len() as u32,
        rows,
        cost,
        digest,
    })
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::os::unix::fs::FileExt;

    use vitrin_mock_shim::rows_tree;
    use vitrin_protocol::tree::Bounds;

    use super::*;

    fn read(tree: &Tree, wanted: &RowsWanted) -> <ReadRows as Job>::Outcome {
        let bytes = tree.encode();
        let fd = vitrin_mock_shim::sealed_memfd_with_bytes(&bytes).unwrap();
        ReadRows {
            payload: StagedTree::of(fd.into(), bytes.len() as u32)?,
            wanted: wanted.clone(),
        }
        .run()
    }

    fn wanted(first: u32, count: u32) -> RowsWanted {
        RowsWanted {
            key: b"list".to_vec(),
            first,
            count,
        }
    }

    /// The agent gets the app's rows as they are, under ids that are no
    /// node's of a tree.
    #[test]
    fn rows_are_served_as_handed_over_under_ids_no_tree_uses() {
        let tree = rows_tree("list", 7_000, 3);
        let handed = read(&tree, &wanted(7_000, 3)).unwrap().unwrap();
        assert_eq!((handed.rows, handed.cost), (3, 7));

        let mut bytes = vec![0; handed.size as usize];
        File::from(handed.fd).read_exact_at(&mut bytes, 0).unwrap();
        assert_eq!(handed.digest, ObservationDigest::of(&bytes));
        let served = Tree::decode(&bytes).unwrap();
        assert!(served.nodes.keys().all(|&id| id >= FIRST_ROW_ID));
        let first = &served.nodes[&served.nodes[&served.root].children[0]];
        assert_eq!(first.properties[&NodeProperty::Name.to_wire()], b"Row 7000");
        // The shape and everything in it is the app's: only the ids differ.
        let own: Vec<u32> = tree.nodes.keys().copied().collect();
        assert_eq!(relabel(served, &own), tree);
    }

    /// Fewer than asked for, none at all included, is an answer.
    #[test]
    fn a_list_may_end_before_the_range_does() {
        for n in [0, 1, 4] {
            let handed = read(&rows_tree("list", 5, n), &wanted(5, 5)).unwrap();
            assert_eq!(handed.unwrap().rows, n);
        }
    }

    #[test]
    fn an_answer_that_is_not_the_rows_asked_for_is_an_invalid_tree() {
        let good = || rows_tree("list", 5, 3);
        let mut bounds = good();
        bounds.nodes.get_mut(&3).unwrap().bounds = Some(Bounds {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        });
        let mut synthetic = good();
        synthetic.nodes.get_mut(&3).unwrap().states = vec![NodeState::Synthetic.to_wire()];
        let mut keyless = good();
        keyless.nodes.get_mut(&1).unwrap().properties.clear();
        let mut heading = good();
        heading.nodes.get_mut(&4).unwrap().role = NodeRole::Heading.to_wire();
        let mut gap = good();
        gap.nodes
            .get_mut(&6)
            .unwrap()
            .properties
            .insert(NodeProperty::PositionInSet.to_wire(), vec![8, 0, 0, 0]);
        let mut unplaced = good();
        unplaced
            .nodes
            .get_mut(&2)
            .unwrap()
            .properties
            .remove(&NodeProperty::PositionInSet.to_wire());
        for (tree, rule) in [
            (Tree::empty(), "no_container"),
            (rows_tree("other", 5, 3), "wrong_container"),
            (keyless, "wrong_container"),
            (bounds, "bounds"),
            (synthetic, "synthetic"),
            (rows_tree("list", 5, 4), "too_many_rows"),
            (heading, "not_a_row"),
            (rows_tree("list", 6, 3), "position"),
            (gap, "position"),
            (unplaced, "position"),
        ] {
            let refused = read(&tree, &wanted(5, 3)).unwrap_err();
            assert_eq!(refused, InvalidTree::NotTheRows(rule));
            assert_eq!(refused.reader_rule(), Some(rule));
        }
    }

    /// The bounds are every tree's: the envelope's before a byte of the
    /// payload is copied, and the grammar's when it is read.
    #[test]
    fn an_answer_over_a_trees_bounds_is_refused_as_a_tree_is() {
        let fd = vitrin_mock_shim::sealed_memfd_with_bytes(&[0; 16]).unwrap();
        let size = super::super::MAX_TREE_BYTES + 1;
        assert_eq!(
            StagedTree::of(fd.into(), size).unwrap_err(),
            InvalidTree::OverBound { size }
        );
        let mut torn = rows_tree("list", 5, 3).encode();
        let last = torn.len() - 1;
        torn[last] ^= 0xff;
        let fd = vitrin_mock_shim::sealed_memfd_with_bytes(&torn).unwrap();
        let payload = StagedTree::of(fd.into(), torn.len() as u32).unwrap();
        let job = ReadRows {
            payload,
            wanted: wanted(5, 3),
        };
        assert!(matches!(job.run(), Err(InvalidTree::Malformed(_))));
    }
}
