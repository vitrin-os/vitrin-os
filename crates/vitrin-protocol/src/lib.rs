// SPDX-License-Identifier: Apache-2.0
//! Vitrin OS wire protocol: message types and codec.
//!
//! This crate is pure data plus encode/decode logic -- **no I/O, no
//! sockets**. Getting bytes and file descriptors on and off a real
//! connection (including the `SCM_RIGHTS` transfer for the one fd-bearing
//! message on some interfaces) is a different crate's job.
//!
//! - [`error::DecodeError`] is this crate's own hand-written Rust-side error
//!   type for decode failures. It is distinct from
//!   [`generated::vitrin_handshake::Error`], which is wire *data* (the
//!   `vitrin_handshake.error` enum defined in `protocol/vitrin-v0.xml`) --
//!   see that type's bridge method [`error::DecodeError::to_wire_error`].
//! - [`fixed::Fixed`] is the 24.8 fixed-point wire type.
//! - [`wire`] holds the low-level, hand-written byte-buffer primitives every
//!   generated message's `encode`/`decode` is built from.
//! - [`generated`] holds one module per protocol interface, produced by
//!   `vitrin-scanner` from `protocol/vitrin-v0.xml`. Regenerate with
//!   `cargo xtask codegen`; never hand-edit anything under `src/generated/`.
//! - [`terminals`] holds hand-written frame builders for the three
//!   designation messages, for two reasons its own docs give: the fd-bearing
//!   pair cannot be built by a sender that must keep its one descriptor, and
//!   `vitrin-core` is forbidden by its own single-enforcement-path census
//!   from uttering the powerbox refusal event's type name.
//! - [`tree`] reads and writes the semantic tree payload the IDL carries
//!   by fd (`docs/protocol/12-semantic-nodes.md`): `canonical_v1` full
//!   trees and deltas, with the reference differ and applier (P2.2.2).

pub mod error;
pub mod fixed;
pub mod generated;
pub mod terminals;
pub mod tree;
pub mod wire;

pub use error::DecodeError;
pub use fixed::Fixed;
