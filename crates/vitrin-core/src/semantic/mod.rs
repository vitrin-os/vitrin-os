// SPDX-License-Identifier: MPL-2.0
//! Semantic trees: the core reads them, stores them, and serves each
//! observer the change since the tree it holds (P2.1.6, issue #328; P2.2.4).
//!
//! A shim normalizes its app's accessibility tree into the canonical_v1
//! payload `docs/protocol/12-semantic-nodes.md` specifies and stages it with
//! `vitrin_shim_surface.push_tree`; the core keeps the descriptor, and at the
//! next `commit` copies the payload in, reads it, latches it, and hands a
//! sealed copy to any principal whose `observe_tree` the enforcement
//! chokepoint admits: the tree whole, or a delta against the tree that
//! observer holds. Five pieces, one per stage:
//!
//! - [`PendingTree`] is the shim side: one per surface, it checks a push's
//!   **envelope** (the IDL's `invalid_tree` conditions: the 16 MiB bound, a
//!   strictly increasing serial, a sealed fd at least `size` long, a sound
//!   header) and holds the fd until the commit ([`StagedTree`]).
//! - [`worker`] is where a committed tree is read ([`ReadTree`]) and
//!   prepared for its latch, off the event loop.
//! - [`TreeSlot`] is the view side: one per realm's
//!   [`Scene`](crate::scene::Scene), it holds the committed tree and the
//!   view's epoch, and changes the two together ([`epoch`], P2.2.3), with
//!   the trees it showed before, retained as delta bases ([`delta`]).
//! - [`TreeSlot::answer`] decides the reply to one `observe_tree`: a full
//!   tree when one of the IDL's resync triggers holds, a delta otherwise
//!   ([`delta`], P2.2.4).
//! - [`render_tree`] is the serve side: an admitted `observe_tree`'s answer,
//!   copied into a fresh sealed memfd, plus its B1 digest.
//!
//! # The core reads the payload, at commit (P2.2.4)
//!
//! In E2.1 it did not: a tree was bytes the core bounded, sealed and served
//! back verbatim, and every reader checked the grammar. A delta changes
//! that. To diff two trees the core has to read both, and a stored tree that
//! does not read could be neither a base nor a target, so an observer would
//! be served it whole for no trigger the IDL names. So the core reads every
//! push with the same strict reader every client uses
//! ([`vitrin_protocol::tree`]), and a payload that breaks one rule of the
//! page is one more `invalid_tree` condition ([`InvalidTree::Malformed`]),
//! refused at the commit that would latch it rather than discovered by an
//! observer. The reader is the reference one from `vitrin-protocol`, written
//! against the page and held to it by its own property tests; the core keeps
//! no second parser.
//!
//! It read them at the push until GHSA-xw4h-mw8h-qx9r. A push costs its
//! sender a few bytes and need not be followed by a commit, so a shim could
//! make the core read any number of trees nobody would ever be served, and
//! hold one per surface. Now a push costs the core an `fstat` and a 16-byte
//! read, a connection holds one staged descriptor, and a tree is read once,
//! when it is about to be shown, on a thread of its connection's own
//! ([`worker`]). Latching it costs the event loop the same whatever its size.
//! Answering an `observe_tree` does not: that is paid by the observer's rate
//! ceiling, not here.
//!
//! # The core serves its own ids (P2.2.1)
//!
//! A read tree is in the shim's ids, which are preorder positions and mean
//! nothing in the shim's next push. They never leave the core: the commit
//! that latches a tree rebinds it to the view's **core ids** first
//! ([`identity`], [`epoch::LatchBase::prepare`]), and the slot stores, retains and
//! serves the tree in those. One id names one element of the view for as
//! long as the core can tell it is the same element, and is invalidated,
//! never reissued, once it cannot. So a delta is as small as the change it
//! describes, and an agent's held node either still names its element or
//! is gone from the tree.
//!
//! # No authority code here, and none is wanted
//!
//! Serving a tree is a use of the `observe` verb, judged by
//! [`crate::enforcement::Chokepoint::enforce_use`] exactly as a capture is:
//! revocation, expiry, rate ceilings, `no_surface` and `consent_held` apply
//! to trees because trees go through the same gate, not because this module
//! asks. [`render_tree`] cannot refuse, cannot allow and cannot speak on the
//! wire, and the chokepoint's single-path test pins that it has exactly one
//! caller outside this module: the chokepoint, after admission. Which reply
//! an admitted request gets is not authority either: by then the observer
//! may see the whole tree, and a delta is the same tree, smaller.
//!
//! # Which tree, and which version
//!
//! One tree per surface, and a realm has one surface (the MVP's single
//! maximized model, `scene`), so the committed tree lives beside the
//! committed pixels in that realm's scene and is cleared with them when the
//! shim connection dies. A realm whose shim died is refused `no_surface`
//! before anything here is read, and its slot is empty by then anyway: a
//! stale tree is not servable by two separate mechanisms.
//!
//! `tree_ready.version` is "the view's epoch value at which this tree was
//! current: one monotonic per-view counter, never reused within a session".
//! That counter is [`epoch`]'s (P2.2.3): it moves on new pixels, on a latched
//! tree, on the view's geometry and on its stacking, and it lives in the
//! slot beside the tree it stamps, which lives in the realm's scene, which
//! the session never drops. So a shim that dies and comes back continues
//! the count rather than restarting it.
//!
//! **What the version is not:** the shim's own push serial. That one is per
//! shim connection and the IDL says so ("it is not the view's epoch, which
//! the core stamps"); serving it would hand observers a number that restarts
//! at 1 every time a shim does.
//!
//! # Pixels and tree are latched together, and served from different places
//!
//! The tree latches at the same `commit` as the buffer it describes. It is
//! served from the scene, though, while a capture is served from the
//! session's view cache, which refreshes at the next composite. Inside one
//! dispatch round a `capture_frame` can therefore still see the previous
//! frame while `observe_tree` already sees the new tree. Both move the one
//! view epoch, but `frame_ready` carries no epoch on the wire: pairing a
//! frame with the epoch it was composed at is E2.3's. Until then the version
//! says which tree an observer holds, and nothing claims a tree and a frame
//! are of the same instant.

mod identity;

use std::fmt;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use rustix::fs::SealFlags;
use vitrin_ipc::ReceivedFd;
use vitrin_protocol::generated::vitrin_view::{events::TreeReady, TreeFlags};
use vitrin_protocol::tree::{Tree, TreeError};

use crate::grants::NodeTarget;
use crate::recorder::ObservationDigest;

mod delta;
mod epoch;
mod naming;
mod rows;
mod runs;
mod scope;
pub(crate) mod worker;

#[cfg(test)]
pub(crate) use delta::WALKED_PER_SECOND;
pub(crate) use delta::{AheadOfView, Answer, ServedVersions, WalkBudget};
#[cfg(test)]
pub(crate) use epoch::TreeSnapshot;
pub(crate) use epoch::{EpochCause, InvalidationCounts, LatchBase, Moved, Prepared, TreeSlot};
pub(crate) use naming::Naming;
pub(crate) use rows::{HandedRows, ReadRows, RowsWanted};
pub(crate) use scope::{node_rect, NodeScope, PlacedSurface, TreeIndex};

/// The payload bound (`docs/protocol/12-semantic-nodes.md`, "Bounds that
/// hold the core's memory"): 16 MiB. Checked first and on its own, before
/// the fd is touched, because it is the one that holds the core's memory;
/// the node, state and property bounds are the reader's, at [`ReadTree::read`].
pub(crate) const MAX_TREE_BYTES: u32 = 16 * 1024 * 1024;

/// The empty tree: the canonical_v1 header alone, `node_count` and `root`
/// both 0 -- the page's first worked example, byte for byte. Served with
/// version 0 by a view for which no tree is stored.
pub(crate) const EMPTY_TREE: [u8; 16] = [
    0x56, 0x54, 0x52, 0x45, // "VTRE"
    0x01, 0x00, 0x00, 0x00, // format 1
    0x00, 0x00, 0x00, 0x00, // node_count 0
    0x00, 0x00, 0x00, 0x00, // root 0
];

/// The seals a pushed tree's memfd must carry: with these its bytes can no
/// longer change, so the copy taken here is the payload the shim sent and
/// not a snapshot of something still being written.
const REQUIRED_SEALS: SealFlags = SealFlags::SHRINK
    .union(SealFlags::GROW)
    .union(SealFlags::WRITE);

/// Why a `push_tree` or a `push_rows` is the log-and-close condition
/// `invalid_tree`. Each variant is one of the IDL's named conditions, so a log
/// line says which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InvalidTree {
    /// `size` is over [`MAX_TREE_BYTES`].
    OverBound { size: u32 },
    /// The serial did not increase strictly on this surface.
    SerialNotIncreasing { version: u32, last: u32 },
    /// The fd is not a memfd, or is one without the shrink, grow and write
    /// seals.
    Unsealed,
    /// The memfd holds fewer than `size` bytes.
    Short { size: u32, actual: u64 },
    /// The bytes could not be read out of a memfd that passed every check
    /// above. Not one of the IDL's named conditions by itself; it is one of
    /// them in disguise (a memfd that cannot be read is not a payload of
    /// `size` bytes) and is closed the same way rather than given a meaning
    /// of its own.
    Unreadable(String),
    /// The payload breaks a rule of `docs/protocol/12-semantic-nodes.md`'s
    /// full-tree grammar (P2.2.4): the reader's [`TreeError`] names which.
    Malformed(TreeError),
    /// The payload of a `push_rows` is a tree and not the rows the core asked
    /// for (P2.5.7): which of that request's own rules it breaks.
    NotTheRows(&'static str),
}

impl InvalidTree {
    /// The condition's name, from a closed vocabulary, for the recorder's
    /// `tree_refused` entry (P2.5.3): never free-form text, so a journal
    /// reader can switch on it, and never a byte of the payload.
    pub fn label(&self) -> &'static str {
        match self {
            InvalidTree::OverBound { .. } => "over_bound",
            InvalidTree::SerialNotIncreasing { .. } => "serial_not_increasing",
            InvalidTree::Unsealed => "unsealed",
            InvalidTree::Short { .. } => "short",
            InvalidTree::Unreadable(_) => "unreadable",
            InvalidTree::Malformed(_) => "malformed",
            InvalidTree::NotTheRows(_) => "not_the_rows",
        }
    }

    /// For `malformed`, the page's rule the reader refused it by, named as
    /// the reader names it, and for `not_the_rows` the one of `push_rows`;
    /// `None` for the envelope conditions.
    pub fn reader_rule(&self) -> Option<&'static str> {
        let err = match self {
            InvalidTree::Malformed(err) => err,
            InvalidTree::NotTheRows(rule) => return Some(rule),
            _ => return None,
        };
        Some(match err {
            TreeError::TooLarge(_) => "too_large",
            TreeError::Truncated => "truncated",
            TreeError::TrailingBytes => "trailing_bytes",
            TreeError::BadMagic => "bad_magic",
            TreeError::BadFormat(_) => "bad_format",
            TreeError::LengthMismatch { .. } => "length_mismatch",
            TreeError::IdOrder { .. } => "id_order",
            TreeError::BadRole { .. } => "bad_role",
            TreeError::RecordFlags { .. } => "record_flags",
            TreeError::BadStates { .. } => "bad_states",
            TreeError::BadProperties { .. } => "bad_properties",
            TreeError::NodeBounds { .. } => "node_bounds",
            TreeError::TooManyNodes => "too_many_nodes",
            TreeError::TooManyProperties => "too_many_properties",
            TreeError::Root { .. } => "root",
            TreeError::DanglingChild { .. } => "dangling_child",
            TreeError::Parentage { .. } => "parentage",
            TreeError::Unreachable { .. } => "unreachable",
            // The delta rules: a full tree never reaches them, and a
            // reader that one day did would still be named, not dropped.
            TreeError::BaseVersion { .. } => "base_version",
            TreeError::VersionOrder => "version_order",
            TreeError::UnknownOp(_) => "unknown_op",
            TreeError::OpOrder => "op_order",
            TreeError::BadSplice { .. } => "bad_splice",
            TreeError::BadRemove { .. } => "bad_remove",
            TreeError::IdReuse { .. } => "id_reuse",
            TreeError::BadPatch { .. } => "bad_patch",
        })
    }
}

impl fmt::Display for InvalidTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InvalidTree::OverBound { size } => write!(
                f,
                "payload of {size} bytes is over the {MAX_TREE_BYTES}-byte bound"
            ),
            InvalidTree::SerialNotIncreasing { version, last } => write!(
                f,
                "serial {version} does not increase strictly (last was {last})"
            ),
            InvalidTree::Unsealed => write!(
                f,
                "the fd is not a memfd sealed against shrinking, growing and writing"
            ),
            InvalidTree::Short { size, actual } => {
                write!(f, "the memfd holds {actual} bytes, fewer than size {size}")
            }
            InvalidTree::Unreadable(err) => write!(f, "the payload could not be read: {err}"),
            InvalidTree::Malformed(err) => {
                write!(f, "the payload is not a canonical_v1 tree: {err}")
            }
            InvalidTree::NotTheRows(rule) => {
                write!(f, "the payload is not the rows that were asked for: {rule}")
            }
        }
    }
}

/// One surface's tree as the shim stages it: the serial last accepted and
/// the payload waiting for the next `commit`.
///
/// Double-buffered surface state, like a pending attach: a second push
/// before the commit replaces the first, and a commit with no push leaves
/// the committed tree alone.
#[derive(Debug, Default)]
pub(crate) struct PendingTree {
    /// The last serial this surface accepted; 0 before the first push, so
    /// the first serial must be at least 1.
    last_serial: u32,
    staged: Option<StagedTree>,
}

/// A payload that passed every check it gets when it arrives, still in the
/// shim's memfd. Sealed, so what a later [`read`](Self::read) finds there is what
/// the shim sent, and its memory is still the shim's to account for.
#[derive(Debug)]
pub(crate) struct StagedTree {
    fd: ReceivedFd,
    size: u32,
    /// The node count the header claims, within the bound. The reader holds
    /// the payload to it.
    nodes: u32,
}

/// A payload that passed the strict reader: its bytes, and the tree they
/// encode. `canonical_v1` has one encoding per tree, so the bytes are the
/// tree's canonical encoding. Read, it is the shim's push in the shim's
/// ids; latched, the slot holds the same tree in core ids and that tree's
/// encoding, which is what a full-tree reply serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadTree {
    pub bytes: Arc<[u8]>,
    pub tree: Tree,
}

impl ReadTree {
    /// Read `bytes` as a full tree, rejecting it unless every rule of the
    /// page holds.
    pub fn read(bytes: impl Into<Arc<[u8]>>) -> Result<Self, TreeError> {
        let bytes = bytes.into();
        let tree = Tree::decode(&bytes)?;
        Ok(Self { bytes, tree })
    }
}

impl PendingTree {
    /// Check one `push_tree`'s envelope ([`StagedTree::of`]) and keep its
    /// descriptor. The serial moves only for a push that passed.
    pub fn stage(&mut self, fd: ReceivedFd, size: u32, version: u32) -> Result<(), InvalidTree> {
        if version <= self.last_serial {
            return Err(InvalidTree::SerialNotIncreasing {
                version,
                last: self.last_serial,
            });
        }
        self.staged = Some(StagedTree::of(fd, size)?);
        self.last_serial = version;
        Ok(())
    }

    /// The staged tree, taken by the `commit` that latches it.
    pub fn take(&mut self) -> Option<StagedTree> {
        self.staged.take()
    }
}

impl StagedTree {
    /// Check the envelope of a payload a shim sent, and keep its descriptor.
    ///
    /// The checks run cheapest first, and none reads past the payload's
    /// header: a payload over the bound is refused before the fd is touched,
    /// so a hostile `size` costs the core nothing, and one whose header
    /// breaks a rule is refused after a 16-byte read (P2.5.3). The rest of
    /// the payload's rules are checked when it is [`read`](Self::read).
    pub fn of(fd: ReceivedFd, size: u32) -> Result<Self, InvalidTree> {
        if size > MAX_TREE_BYTES {
            return Err(InvalidTree::OverBound { size });
        }
        // `fcntl_get_seals` fails on anything that is not a memfd, which is
        // what keeps the reads from reaching a FUSE file or a pipe; the
        // seals themselves are what keeps them from racing a writer.
        let seals = rustix::fs::fcntl_get_seals(&fd).map_err(|_| InvalidTree::Unsealed)?;
        if !seals.contains(REQUIRED_SEALS) {
            return Err(InvalidTree::Unsealed);
        }
        let actual = rustix::fs::fstat(&fd)
            .map_err(|err| InvalidTree::Unreadable(err.to_string()))?
            .st_size;
        let actual = u64::try_from(actual).unwrap_or(0);
        if actual < u64::from(size) {
            return Err(InvalidTree::Short { size, actual });
        }
        // The header (P2.5.3): a payload its own header refuses -- a node
        // count over the bound above all, which is how a tree deeper or
        // wider than any payload may be arrives -- is refused at its push,
        // for the cost of 16 bytes. The rules and their order are the
        // reader's (`Tree::check_header` is `Tree::decode`'s first step), so
        // this refuses nothing the full read would accept and names the same
        // rule it would.
        let mut header = [0u8; vitrin_protocol::tree::FULL_HEADER_BYTES];
        let head = header.len().min(size as usize);
        read_at_start(&fd, &mut header[..head])?;
        let nodes =
            Tree::check_header(&header[..head], size as usize).map_err(InvalidTree::Malformed)?;
        Ok(Self {
            fd,
            size,
            nodes: nodes as u32,
        })
    }

    /// Where in the descriptor table it is held.
    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_fd().as_raw_fd()
    }

    /// What reading it costs, in nodes.
    pub(super) fn cost(&self) -> u32 {
        self.nodes.max(self.size / delta::BYTES_PER_NODE as u32)
    }

    /// Copy the payload in and read it, rejecting it unless every rule of
    /// the page holds. This is what costs, so not on the event loop.
    pub fn read(self) -> Result<ReadTree, InvalidTree> {
        let mut bytes = vec![0u8; self.size as usize];
        read_at_start(&self.fd, &mut bytes)?;
        ReadTree::read(bytes).map_err(InvalidTree::Malformed)
    }
}

/// Fill `buf` from the start of a memfd, leaving its offset alone.
fn read_at_start(fd: &ReceivedFd, buf: &mut [u8]) -> Result<(), InvalidTree> {
    let unreadable = |err: io::Error| InvalidTree::Unreadable(err.to_string());
    let fd = fd.as_fd().try_clone_to_owned().map_err(unreadable)?;
    File::from(fd).read_exact_at(buf, 0).map_err(unreadable)
}

/// What an admitted `observe_tree` delivered: the event to send (its fd is
/// the fresh sealed copy), and what the recorder states about it.
#[derive(Debug)]
pub(crate) struct ServedTree {
    pub ready: TreeReady,
    pub digest: ObservationDigest,
    /// The delta's base, `None` for a full tree.
    pub base: Option<u32>,
    /// What it cost the event loop, for [`WalkBudget::charge`].
    pub walked: usize,
}

/// Why an admitted `observe_tree` delivered nothing.
#[derive(Debug)]
pub(crate) enum ServeTreeError {
    /// `since_version` is above the view's epoch: the caller closes the
    /// connection `invalid_argument` (IDL `observe_tree`).
    Ahead(AheadOfView),
    /// The copy failed: the caller refuses `internal`.
    Io(io::Error),
}

/// The serve side of an **admitted** `observe_tree`: answer it from the
/// view's slot ([`TreeSlot::answer`]), copy the answer into a fresh memfd
/// sealed exactly as a capture's is, digest the bytes the observer will
/// receive, and remember the version in the view object's `served` record.
///
/// The copy goes through [`crate::capture::sealed_frame_memfd`] rather than
/// a second exporter, so "every byte that leaves this process for an
/// observer leaves as a sealed copy" stays one function's property. The
/// digest is taken over the same slice that is written, as
/// [`crate::capture::render_frame`]'s is, so the recorder's B1 entry and
/// the delivered payload cannot disagree, delta or full.
///
/// `served` is updated only once the copy exists, so a request that
/// delivered nothing leaves the object's record as it was.
///
/// `scope` is a `node:` grant's node (P2.2.6): the answer is then over that
/// node's subtree in every tree, and nothing outside it is served, whole or
/// as a delta ([`TreeSlot::answer_scoped`]). While other text names the node
/// than when the grant was asked for, the answer is the empty tree whole
/// ([`TreeSlot::answer_renamed`]).
pub(crate) fn render_tree(
    slot: &TreeSlot,
    since_version: u32,
    served: &mut ServedVersions,
    scope: Option<NodeTarget>,
) -> Result<ServedTree, ServeTreeError> {
    let whole;
    let scoped;
    let walked;
    let mut holds_version = true;
    let (bytes, flags, base, version): (&[u8], TreeFlags, Option<u32>, u32) = match scope {
        None => {
            walked = slot.diff_cost(since_version, served);
            whole = slot
                .answer(since_version, served)
                .map_err(ServeTreeError::Ahead)?;
            let version = whole.version();
            match &whole {
                Answer::Full { bytes, why, .. } => {
                    tracing::trace!(since_version, version, ?why, "observe_tree: full tree");
                    (bytes, TreeFlags::default(), None, version)
                }
                Answer::Delta { bytes, base, .. } => {
                    (bytes, TreeFlags::DELTA, Some(*base), version)
                }
            }
        }
        Some(target) => {
            let node = target.selector;
            let in_tree = slot
                .tree()
                .is_some_and(|t| t.nodes.contains_key(&node.id()));
            scoped = if in_tree && !slot.still_names(target) {
                // The observer holds the empty tree and not the subtree at
                // this version, so no delta may be taken from it: should the
                // node get its text back, the next answer is a full tree.
                holds_version = false;
                slot.answer_renamed(since_version)
            } else {
                slot.answer_scoped(since_version, served, node)
            }
            .map_err(ServeTreeError::Ahead)?;
            walked = scoped.walked;
            let flags = if scoped.base.is_some() {
                TreeFlags::DELTA
            } else {
                tracing::trace!(since_version, scoped.version, why = ?scoped.why, "observe_tree: full subtree");
                TreeFlags::default()
            };
            (&scoped.bytes, flags, scoped.base, scoped.version)
        }
    };
    let size = u32::try_from(bytes.len()).map_err(|_| {
        ServeTreeError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "a tree reply is over the payload bound",
        ))
    })?;
    let digest = ObservationDigest::of(bytes);
    let fd = crate::capture::sealed_frame_memfd(bytes).map_err(ServeTreeError::Io)?;
    if holds_version {
        served.record(version);
    }
    Ok(ServedTree {
        ready: TreeReady {
            fd,
            size,
            version,
            flags,
        },
        digest,
        base,
        walked,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::os::fd::OwnedFd;

    use rustix::fs::MemfdFlags;
    use vitrin_protocol::generated::vitrin_view::NodeRole;
    use vitrin_protocol::tree::{Delta, Node};

    use super::*;

    fn memfd(bytes: &[u8], seals: SealFlags) -> OwnedFd {
        let fd = rustix::fs::memfd_create("tree-test", MemfdFlags::ALLOW_SEALING).unwrap();
        let mut file = File::from(fd);
        file.write_all(bytes).unwrap();
        if !seals.is_empty() {
            rustix::fs::fcntl_add_seals(&file, seals).unwrap();
        }
        OwnedFd::from(file)
    }

    fn sealed(bytes: &[u8]) -> OwnedFd {
        memfd(bytes, REQUIRED_SEALS)
    }

    /// The canonical encoding of a one-node tree named `tag`. Its source
    /// key is the same whatever the name, as a toolkit's object is across
    /// a rename, so the node keeps its core id from one tree to the next.
    fn tree_bytes(tag: &str) -> Vec<u8> {
        let mut node = Node {
            role: NodeRole::Button.to_wire(),
            ..Node::default()
        };
        node.properties.insert(1, tag.as_bytes().to_vec());
        node.properties.insert(
            vitrin_protocol::generated::vitrin_view::NodeProperty::SourceKey.to_wire(),
            b"button".to_vec(),
        );
        Tree {
            root: 1,
            nodes: BTreeMap::from([(1, node)]),
        }
        .encode()
    }

    fn stage(pending: &mut PendingTree, bytes: &[u8], serial: u32) -> Result<(), InvalidTree> {
        pending.stage(sealed(bytes).into(), bytes.len() as u32, serial)
    }

    fn read_back(fd: OwnedFd, size: u32) -> Vec<u8> {
        let mut back = vec![0u8; size as usize];
        File::from(fd).read_exact_at(&mut back, 0).unwrap();
        back
    }

    #[test]
    fn the_empty_tree_is_the_pages_worked_example() {
        assert_eq!(
            EMPTY_TREE,
            [0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(Tree::decode(&EMPTY_TREE), Ok(Tree::empty()));
        let slot = TreeSlot::default();
        assert_eq!(
            slot.snapshot(),
            TreeSnapshot {
                bytes: &EMPTY_TREE,
                version: 0
            }
        );
    }

    /// While other text names its node, a `node:` grant is served the empty
    /// tree whole, and the version it is served at is no base: once the text
    /// is back, the subtree is too, whatever the observer says it holds.
    #[test]
    fn a_renamed_nodes_empty_answer_is_never_a_delta_base() {
        let mut slot = TreeSlot::default();
        let push = |slot: &mut TreeSlot, name| {
            let tree = ReadTree::read(tree_bytes(name)).unwrap();
            slot.latch(tree).unwrap()
        };
        push(&mut slot, "Row 5");
        let id = slot.tree().unwrap().root;
        let selector = crate::grants::NodeSelector::parse(&format!("node:{id}")).unwrap();
        let target = slot.target(selector);
        let mut served = ServedVersions::default();
        let observe = |slot: &TreeSlot, since, served: &mut ServedVersions| {
            let answer = render_tree(slot, since, served, Some(target)).unwrap();
            let (version, size) = (answer.ready.version, answer.ready.size);
            let delta = answer.base.is_some();
            (version, delta, read_back(answer.ready.fd, size))
        };
        let (first, _, held) = observe(&slot, 0, &mut served);
        assert_eq!(Tree::decode(&held).unwrap().root, id);

        push(&mut slot, "Row 4");
        let (second, delta, empty) = observe(&slot, first, &mut served);
        assert!(second > first && !delta, "a full tree, at the version now");
        assert_eq!(empty, EMPTY_TREE);
        assert!(render_tree(&slot, second + 1, &mut served, Some(target)).is_err());

        push(&mut slot, "Row 5");
        let (_, delta, back) = observe(&slot, second, &mut served);
        assert!(!delta, "nothing is based on the empty answer");
        assert_eq!(Tree::decode(&back).unwrap().root, id);
    }

    #[test]
    fn a_pushed_tree_is_kept_until_the_commit_and_taken_once() {
        let mut pending = PendingTree::default();
        stage(&mut pending, &tree_bytes("one"), 1).unwrap();
        // A second push before the commit replaces the first.
        stage(&mut pending, &tree_bytes("two"), 2).unwrap();
        let taken = pending.take().unwrap().read().unwrap();
        assert_eq!(&*taken.bytes, &tree_bytes("two")[..]);
        assert_eq!(taken.tree, Tree::decode(&tree_bytes("two")).unwrap());
        assert!(
            pending.take().is_none(),
            "a commit takes the staged tree once"
        );
    }

    #[test]
    fn only_size_bytes_are_copied_from_a_longer_memfd() {
        let mut pending = PendingTree::default();
        let tree = tree_bytes("exact");
        let mut longer = tree.clone();
        longer.extend_from_slice(b"and-trailing");
        pending
            .stage(sealed(&longer).into(), tree.len() as u32, 1)
            .unwrap();
        assert_eq!(&*pending.take().unwrap().read().unwrap().bytes, &tree[..]);
    }

    #[test]
    fn every_invalid_tree_condition_is_refused_by_name() {
        let mut pending = PendingTree::default();
        let good = tree_bytes("x");
        let size = good.len() as u32;
        assert_eq!(
            pending.stage(sealed(&good).into(), MAX_TREE_BYTES + 1, 1),
            Err(InvalidTree::OverBound {
                size: MAX_TREE_BYTES + 1
            })
        );
        assert_eq!(
            stage(&mut pending, &good, 0),
            Err(InvalidTree::SerialNotIncreasing {
                version: 0,
                last: 0
            }),
            "the first serial must be at least 1"
        );
        stage(&mut pending, &good, 5).unwrap();
        assert_eq!(
            stage(&mut pending, &good, 5),
            Err(InvalidTree::SerialNotIncreasing {
                version: 5,
                last: 5
            })
        );
        assert_eq!(
            pending.stage(memfd(&good, SealFlags::empty()).into(), size, 6),
            Err(InvalidTree::Unsealed)
        );
        assert_eq!(
            pending.stage(
                memfd(&good, SealFlags::SHRINK.union(SealFlags::GROW)).into(),
                size,
                6
            ),
            Err(InvalidTree::Unsealed),
            "a memfd that can still be written is not sealed"
        );
        let (socket, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        assert_eq!(
            pending.stage(OwnedFd::from(socket).into(), 0, 6),
            Err(InvalidTree::Unsealed),
            "an fd that is not a memfd is refused before it is read"
        );
        assert_eq!(
            pending.stage(sealed(&good).into(), size + 1, 6),
            Err(InvalidTree::Short {
                size: size + 1,
                actual: u64::from(size)
            })
        );
        // The payload's header must read (P2.5.3).
        assert_eq!(
            stage(&mut pending, b"VTRE-not-a-tree", 6),
            Err(InvalidTree::Malformed(
                Tree::decode(b"VTRE-not-a-tree").unwrap_err()
            ))
        );
        assert!(
            pending.take().is_some(),
            "a refused push leaves the last good one staged"
        );
        // ... and the serial where the last good one put it.
        stage(&mut pending, &good, 6).unwrap();

        // Past the header, a push is not read: its commit finds out.
        let mut rootless = good.clone();
        rootless[12] = 9;
        for (serial, bad) in [(7, &good[..good.len() - 1]), (8, &rootless)] {
            stage(&mut pending, bad, serial).unwrap();
            assert!(matches!(
                pending.take().unwrap().read(),
                Err(InvalidTree::Malformed(_))
            ));
        }
    }

    // --- P2.5.3: what a tree that breaks a bound costs the core ------------

    /// A chain of `n` nodes, each the only child of the one before, encoded
    /// straight from the page rather than through [`Tree::encode`], so that a
    /// payload the reader must refuse can be built at all. 48 bytes a node,
    /// 44 for the last.
    fn chain_bytes(n: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + 48 * n as usize);
        out.extend_from_slice(b"VTRE");
        for word in [1, n, 1] {
            out.extend_from_slice(&u32::to_le_bytes(word));
        }
        for id in 1..=n {
            let kids: &[u32] = if id < n { &[id + 1] } else { &[] };
            let record_len = 40 + 4 * kids.len() as u32;
            let mut words = vec![record_len, id, NodeRole::Label.to_wire(), 0, 0, 0, 0, 0, 0];
            words.push(kids.len() as u32);
            words.extend_from_slice(kids);
            words.push(0);
            for word in words {
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
        out
    }

    /// The env var that runs [`a_tree_over_a_bound_is_refused_for_under_8_mb`]
    /// as one measured case instead of as the parent of all three, and the
    /// test name the parent re-runs its own binary with.
    const CAP_CHILD: &str = "VITRIN_TREE_CAP_CHILD";
    const CAP_CHILD_TEST: &str = "semantic::tests::a_tree_over_a_bound_is_refused_for_under_8_mb";

    fn status_kib(field: &str) -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status
            .lines()
            .find(|l| l.starts_with(field))
            .unwrap_or_else(|| panic!("no {field} in /proc/self/status"));
        line[field.len()..]
            .trim()
            .trim_end_matches("kB")
            .trim()
            .parse()
            .unwrap()
    }

    /// One case, in a process of its own: build the payload into a sealed
    /// memfd, drop every copy of it the test holds, reset the peak RSS
    /// (`clear_refs` 5), stage it, and print what staging cost. In its own
    /// process because a peak RSS is per process, and a sibling test on
    /// another thread would otherwise be measured too.
    fn measure_cap_case(case: &str) {
        let (fd, size) = {
            let bytes = match case {
                // 10^6 nodes: over the payload bound before a byte is read.
                "million_nodes" => chain_bytes(1_000_000),
                // 10^5 deep: within the payload bound, over the node bound,
                // which is what bounds depth.
                "hundred_thousand_deep" => chain_bytes(100_000),
                // A header that lies: a payload at the 16 MiB bound whose
                // count is one over the node bound. The read that refuses it
                // must not be the 16 MiB copy.
                "forged_count_at_the_bound" => {
                    let mut bytes = vec![0u8; MAX_TREE_BYTES as usize];
                    bytes[..16].copy_from_slice(&[
                        b'V', b'T', b'R', b'E', 1, 0, 0, 0, 0x01, 0x00, 0x01, 0x00, 1, 0, 0, 0,
                    ]);
                    bytes
                }
                other => panic!("unknown cap case {other}"),
            };
            (sealed(&bytes), bytes.len() as u32)
        };
        let mut pending = PendingTree::default();
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        let base = status_kib("VmRSS:");
        let outcome = pending.stage(fd.into(), size, 1);
        let peak = status_kib("VmHWM:");
        println!(
            "CAP case={case} size={size} delta_kib={} outcome={outcome:?}",
            peak.saturating_sub(base)
        );
        assert!(outcome.is_err(), "{case} was accepted");
        assert!(pending.take().is_none());
    }

    fn run_cap_case(case: &str) -> (u64, String) {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CAP_CHILD_TEST, "--nocapture", "--test-threads=1"])
            .env(CAP_CHILD, case)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "the {case} child failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // libtest prints the test's name on the line the child's output
        // starts on, so the record is found by its tag, not at line start.
        let line = stdout
            .lines()
            .find_map(|l| l.find("CAP case=").map(|at| &l[at..]))
            .unwrap_or_else(|| panic!("the {case} child printed no CAP line:\n{stdout}"));
        let delta = line
            .split_whitespace()
            .find_map(|f| f.strip_prefix("delta_kib="))
            .unwrap()
            .parse()
            .unwrap();
        (delta, line.to_string())
    }

    /// **P2.5.3's cap tests**: a 10^6-node tree and a 10^5-deep tree are
    /// each refused, by the rule the page names, for a measured peak-RSS
    /// delta under 8 MB, and so is a payload at the size bound whose header
    /// lies about its node count. The process survives each (the child
    /// returns, it does not abort). The bound the plan names is 8 MB; what
    /// these cost is a 16-byte read, so the assertion has room for an
    /// allocator's own arenas and nothing like a payload's copy.
    ///
    /// One test with two arms, each doing real work: run plainly, it is the
    /// parent and re-runs itself once per case with [`CAP_CHILD`] set; run
    /// with it set, it is that case's measurement.
    #[test]
    fn a_tree_over_a_bound_is_refused_for_under_8_mb() {
        if let Ok(case) = std::env::var(CAP_CHILD) {
            measure_cap_case(&case);
        } else {
            measure_every_cap_case();
        }
    }

    fn measure_every_cap_case() {
        const LIMIT_KIB: u64 = 8 * 1024;
        for (case, rule) in [
            ("million_nodes", "OverBound"),
            ("hundred_thousand_deep", "TooManyNodes"),
            ("forged_count_at_the_bound", "TooManyNodes"),
        ] {
            let (delta, line) = run_cap_case(case);
            assert!(
                line.contains(rule),
                "{case} was refused for another rule: {line}"
            );
            assert!(
                delta < LIMIT_KIB,
                "{case} cost {delta} KiB of peak RSS, over the 8 MB bound: {line}"
            );
        }
    }

    /// **A cycle in parent links refuses rather than loops**: two nodes that
    /// are each other's only child, cut off from the root, are refused by
    /// the reachability walk -- which is a loop over a worklist, so it ends
    /// after the nodes it can reach.
    #[test]
    fn a_cycle_in_parent_links_is_refused_not_looped() {
        let mut nodes = BTreeMap::new();
        let leaf = |children: Vec<u32>| Node {
            role: NodeRole::Label.to_wire(),
            children,
            ..Node::default()
        };
        nodes.insert(1, leaf(vec![]));
        nodes.insert(2, leaf(vec![3]));
        nodes.insert(3, leaf(vec![2]));
        let bytes = Tree { root: 1, nodes }.encode();
        assert!(matches!(
            ReadTree::read(bytes),
            Err(TreeError::Unreachable { .. })
        ));
        // A cycle through the root is a node with two parents, or the root
        // as a child: refused as well, by the parentage rule.
        let mut nodes = BTreeMap::new();
        nodes.insert(1, leaf(vec![2]));
        nodes.insert(2, leaf(vec![1]));
        let bytes = Tree { root: 1, nodes }.encode();
        assert!(matches!(ReadTree::read(bytes), Err(TreeError::Root { .. })));
    }

    /// **The deepest legal tree goes the whole way**: a chain at the node
    /// bound is read, latched (rebinding every node to a core id), served
    /// whole, latched again with its leaf renamed and served as a delta, and
    /// served scoped to a node near the bottom -- on a test thread's stack,
    /// which is far smaller than the core's, so a recursive walk anywhere on
    /// the path is a stack overflow here rather than in a realm.
    #[test]
    fn the_deepest_legal_tree_is_latched_and_served_without_recursion() {
        let n = vitrin_protocol::tree::MAX_NODES as u32;
        let mut pending = PendingTree::default();
        // Keyed, as the shim keys every node: without keys a changed leaf
        // changes the content of every node above it and nothing is carried.
        let mut keyed = Tree::decode(&chain_bytes(n)).unwrap();
        let key = vitrin_protocol::generated::vitrin_view::NodeProperty::SourceKey.to_wire();
        for (id, node) in &mut keyed.nodes {
            node.properties.insert(key, id.to_le_bytes().to_vec());
        }
        let first = keyed.encode();
        stage(&mut pending, &first, 1).unwrap();
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        let v1 = slot.latch(pending.take().unwrap().read().unwrap()).unwrap();
        let full = render_tree(&slot, 0, &mut served, None).unwrap();
        assert_eq!(full.ready.version, v1);
        assert_eq!(full.base, None);

        let mut renamed = Tree::decode(&first).unwrap();
        renamed
            .nodes
            .get_mut(&n)
            .unwrap()
            .properties
            .insert(1, b"leaf".to_vec());
        stage(&mut pending, &renamed.encode(), 2).unwrap();
        let v2 = slot.latch(pending.take().unwrap().read().unwrap()).unwrap();
        let delta = render_tree(&slot, v1, &mut served, None).unwrap();
        assert_eq!((delta.ready.version, delta.base), (v2, Some(v1)));

        let deep = Tree::decode(slot.snapshot().bytes)
            .unwrap()
            .nodes
            .keys()
            .copied()
            .nth(n as usize - 2)
            .unwrap();
        let scoped = render_tree(
            &slot,
            0,
            &mut served,
            Some(slot.target(crate::grants::NodeSelector::parse(&format!("node:{deep}")).unwrap())),
        )
        .unwrap();
        assert_eq!(scoped.base, None);
    }

    #[test]
    fn serve_tree_serves_a_sealed_copy_and_digests_what_it_sent() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        let one = ReadTree::read(tree_bytes("one").into_boxed_slice()).unwrap();
        let version = slot.latch(one.clone()).unwrap();

        // A full tree: flag clear, the stored bytes, the version remembered.
        let full = render_tree(&slot, 0, &mut served, None).unwrap();
        assert_eq!(full.base, None);
        assert_eq!(full.ready.version, version);
        assert_eq!(full.ready.flags, TreeFlags::default());
        assert_eq!(full.ready.size as usize, one.bytes.len());
        let seals = rustix::fs::fcntl_get_seals(full.ready.fd.as_fd()).unwrap();
        assert!(seals.contains(REQUIRED_SEALS.union(SealFlags::SEAL)));
        let back = read_back(full.ready.fd, full.ready.size);
        assert_eq!(&back[..], &one.bytes[..]);
        assert_eq!(full.digest, ObservationDigest::of(&one.bytes));
        assert!(served.contains(version));

        // A delta: flag set, a VTRD payload against the held version.
        let two = ReadTree::read(tree_bytes("two").into_boxed_slice()).unwrap();
        let now = slot.latch(two.clone()).unwrap();
        let delta = render_tree(&slot, version, &mut served, None).unwrap();
        assert_eq!(delta.base, Some(version));
        assert_eq!(delta.ready.version, now);
        assert_eq!(delta.ready.flags, TreeFlags::DELTA);
        let back = read_back(delta.ready.fd, delta.ready.size);
        assert_eq!(delta.digest, ObservationDigest::of(&back));
        let decoded = Delta::decode(&back).unwrap();
        assert_eq!(decoded.apply(&one.tree, version).unwrap(), two.tree);
        assert!(served.contains(now));
    }

    #[test]
    fn serve_tree_from_the_future_delivers_nothing_and_remembers_nothing() {
        let mut slot = TreeSlot::default();
        let mut served = ServedVersions::default();
        let version = slot
            .latch(ReadTree::read(tree_bytes("one").into_boxed_slice()).unwrap())
            .unwrap();
        match render_tree(&slot, version + 1, &mut served, None) {
            Err(ServeTreeError::Ahead(ahead)) => assert_eq!(
                ahead,
                AheadOfView {
                    since_version: version + 1,
                    epoch: version
                }
            ),
            other => panic!("expected Ahead, got {other:?}"),
        }
        assert_eq!(served, ServedVersions::default());
    }
}
