// SPDX-License-Identifier: Apache-2.0
//! `Tree::check_header` is `Tree::decode`'s first step, nothing more and
//! nothing less (P2.5.3).
//!
//! The core calls it on a pushed tree's first 16 bytes, before it copies the
//! payload out of the shim's memfd, so that a payload whose header already
//! refuses it costs the core 16 bytes rather than up to 16 MiB. That is only
//! sound if it never refuses a payload `decode` accepts, and never accepts
//! one `decode` refuses for a header rule. Both are held here: on arbitrary
//! bytes, on arbitrary bytes behind a valid magic and format (so the node
//! bound is reached), and on the cases the plan names.

use proptest::prelude::*;
use vitrin_protocol::tree::{Tree, TreeError, FULL_HEADER_BYTES, MAX_NODES, MAX_PAYLOAD_BYTES};

/// The errors `check_header` can return: the ones `decode` returns before it
/// reads `root`.
fn is_header_rule(err: &TreeError) -> bool {
    matches!(
        err,
        TreeError::TooLarge(_)
            | TreeError::Truncated
            | TreeError::BadMagic
            | TreeError::BadFormat(_)
            | TreeError::TooManyNodes
    )
}

fn agrees(bytes: &[u8]) -> Result<(), TestCaseError> {
    let head = &bytes[..bytes.len().min(FULL_HEADER_BYTES)];
    let early = Tree::check_header(head, bytes.len());
    let full = Tree::decode(bytes);
    match (&early, &full) {
        (Ok(n), Ok(tree)) => prop_assert_eq!(*n, tree.nodes.len()),
        (Err(e), Err(f)) => prop_assert_eq!(e, f, "the header refused for another rule"),
        (Err(e), Ok(_)) => prop_assert!(false, "the header refused a tree decode accepts: {e:?}"),
        (Ok(_), Err(f)) => prop_assert!(
            !is_header_rule(f) || *f == TreeError::Truncated,
            "the header passed what decode refuses for a header rule: {f:?}"
        ),
    }
    Ok(())
}

fn header(node_count: u32, root: u32) -> Vec<u8> {
    let mut out = b"VTRE".to_vec();
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&node_count.to_le_bytes());
    out.extend_from_slice(&root.to_le_bytes());
    out
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 4096, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn agrees_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..96)) {
        agrees(&bytes)?;
    }

    #[test]
    fn agrees_behind_a_valid_magic(node_count in any::<u32>(), root in any::<u32>(),
            tail in proptest::collection::vec(any::<u8>(), 0..64)) {
        let mut bytes = header(node_count, root);
        bytes.extend_from_slice(&tail);
        agrees(&bytes)?;
    }
}

#[test]
fn the_empty_tree_passes_with_no_nodes() {
    assert_eq!(Tree::check_header(&header(0, 0), 16), Ok(0));
}

#[test]
fn the_bounds_the_plan_names_refuse_at_the_header() {
    // A 10^6-node tree is over the payload bound before its header matters:
    // 44 bytes is the smallest record.
    assert_eq!(
        Tree::check_header(&header(1_000_000, 1), 16 + 44 * 1_000_000),
        Err(TreeError::TooLarge(16 + 44 * 1_000_000))
    );
    // A 10^5-deep chain fits the payload bound (48 bytes a node) and not the
    // node bound, which is what bounds depth: no tree is deeper than it has
    // nodes.
    let len = 16 + 48 * 100_000;
    assert!(len <= MAX_PAYLOAD_BYTES);
    assert_eq!(
        Tree::check_header(&header(100_000, 1), len),
        Err(TreeError::TooManyNodes)
    );
    assert_eq!(
        Tree::check_header(&header(MAX_NODES as u32, 1), len),
        Ok(MAX_NODES)
    );
}

#[test]
fn a_short_header_is_truncated_not_accepted() {
    assert_eq!(
        Tree::check_header(b"VTRE\x01\x00", 6),
        Err(TreeError::Truncated)
    );
    // `len` is the payload's: a header slice longer than it does not count.
    assert_eq!(
        Tree::check_header(&header(0, 0), 8),
        Err(TreeError::Truncated)
    );
}
