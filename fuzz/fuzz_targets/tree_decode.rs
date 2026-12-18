// SPDX-License-Identifier: Apache-2.0
//! Fuzz target: the semantic tree reader, fed arbitrary payloads (P2.5.3).
//!
//! A tree payload is the one untrusted input the core reads that is not a
//! wire frame: `vitrin_shim_surface.push_tree` hands it a memfd, and since
//! E2.5 an app writes the bytes in it and its shim relays them unchanged
//! (docs/protocol/15-vitrin-semantic-v1.md). The core reads every one with
//! `vitrin_protocol::tree` (`Tree::check_header` on the first 16 bytes, then
//! `Tree::decode` on the copy), so that reader is what this target drives.
//!
//! # Input layout
//!
//! The whole input is one payload, byte for byte: what a shim would have put
//! in the memfd. No selector, no framing -- the reader takes a byte slice
//! and nothing else.
//!
//! # What it asserts, for any input
//!
//! - **No panic, no hang.** Every walk in the reader is a loop over the
//!   payload or over arrays its node count sizes, so libFuzzer's own timeout
//!   is the hang detector; nothing here needs to time anything.
//! - **The header check is decode's first step.** `check_header` on the first
//!   16 bytes never refuses what `decode` accepts, returns the node count of
//!   what it accepts, and when it refuses, `decode` refuses for the same
//!   rule. The core relies on this to refuse before copying (P2.5.3).
//! - **What decodes is a valid tree, and canonical.** `validate` holds;
//!   re-encoding and decoding again gives the same tree; and that encoding
//!   is a fixed point (`encode(decode(encode(t))) == encode(t)`), which is
//!   the page's "one encoding per tree". The input itself need not be that
//!   encoding: the reader skips property ids it does not know, so a payload
//!   carrying one decodes to a tree whose encoding is shorter.
//! - **The delta reader too**, on the same bytes: a payload with `VTRD`'s
//!   magic is read as a delta, and one that reads re-encodes to the same
//!   delta. Applying it needs a base this target does not have, and
//!   `tests/tree_delta.rs` holds apply against generated pairs.
#![no_main]

use libfuzzer_sys::fuzz_target;
use vitrin_protocol::tree::{Delta, Tree, FULL_HEADER_BYTES};

fuzz_target!(|data: &[u8]| {
    let head = &data[..data.len().min(FULL_HEADER_BYTES)];
    let early = Tree::check_header(head, data.len());
    match Tree::decode(data) {
        Ok(tree) => {
            assert_eq!(
                early,
                Ok(tree.nodes.len()),
                "the header refused a tree decode accepts"
            );
            assert_eq!(
                tree.validate(),
                Ok(()),
                "decode accepted a tree that does not validate"
            );
            let bytes = tree.encode();
            let again = Tree::decode(&bytes).expect("a decoded tree's encoding does not decode");
            assert_eq!(again, tree, "the tree did not survive its own encoding");
            assert_eq!(again.encode(), bytes, "the encoding is not a fixed point");
        }
        Err(err) => {
            if let Err(header_err) = early {
                assert_eq!(
                    header_err, err,
                    "the header and decode refused for different rules"
                );
            }
        }
    }
    if let Ok(delta) = Delta::decode(data) {
        let bytes = delta.encode();
        let again = Delta::decode(&bytes).expect("a decoded delta's encoding does not decode");
        assert_eq!(again, delta, "the delta did not survive its own encoding");
    }
});
