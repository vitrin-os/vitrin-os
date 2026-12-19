// SPDX-License-Identifier: MPL-2.0
//! Semantic trees: the core reads them, stores them, and serves each
//! observer the change since the tree it holds (P2.1.6, issue #328; P2.2.4).
//!
//! A shim normalizes its app's accessibility tree into the canonical_v1
//! payload `docs/protocol/12-semantic-nodes.md` specifies and stages it with
//! `vitrin_shim_surface.push_tree`; the core copies it in, reads it, latches
//! it at the next `commit`, and hands a sealed copy to any principal whose
//! `observe_tree` the enforcement chokepoint admits: the tree whole, or a
//! delta against the tree that observer holds. Four pieces, one per stage:
//!
//! - [`PendingTree`] is the shim side: one per surface, it checks a push's
//!   **envelope** (the IDL's `invalid_tree` conditions: the 16 MiB bound, a
//!   strictly increasing serial, a sealed fd at least `size` long), copies
//!   the bytes out of the memfd, reads them ([`ReadTree`]), and holds them
//!   until the commit.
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
//! # The core reads the payload, at push (P2.2.4)
//!
//! In E2.1 it did not: a tree was bytes the core bounded, sealed and served
//! back verbatim, and every reader checked the grammar. A delta changes
//! that. To diff two trees the core has to read both, and a stored tree that
//! does not read could be neither a base nor a target, so an observer would
//! be served it whole for no trigger the IDL names. So the core reads every
//! push with the same strict reader every client uses
//! ([`vitrin_protocol::tree`]), and a payload that breaks one rule of the
//! page is one more `invalid_tree` condition ([`InvalidTree::Malformed`]),
//! refused at the push that sent it rather than discovered by an observer.
//! The reader is the reference one from `vitrin-protocol`, written against
//! the page and held to it by its own property tests; the core keeps no
//! second parser.
//!
//! # The core serves its own ids (P2.2.1)
//!
//! A read tree is in the shim's ids, which are preorder positions and mean
//! nothing in the shim's next push. They never leave the core: the commit
//! that latches a tree rebinds it to the view's **core ids** first
//! ([`identity`], [`TreeSlot::latch`]), and the slot stores, retains and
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
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;

use rustix::fs::SealFlags;
use vitrin_protocol::generated::vitrin_view::{events::TreeReady, TreeFlags};
use vitrin_protocol::tree::{Tree, TreeError};

use crate::grants::NodeSelector;
use crate::recorder::ObservationDigest;

mod delta;
mod epoch;
mod scope;

pub(crate) use delta::{AheadOfView, Answer, ServedVersions};
#[cfg(test)]
pub(crate) use epoch::TreeSnapshot;
pub(crate) use epoch::{EpochCause, InvalidationCounts, Moved, TreeSlot};
pub(crate) use scope::{node_rect, NodeScope, PlacedSurface};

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

/// Why a `push_tree` is the log-and-close condition `invalid_tree`. Each
/// variant is one of the IDL's named conditions, so a log line says which.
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
    staged: Option<ReadTree>,
}

/// A payload that passed the strict reader: its bytes, and the tree they
/// encode. `canonical_v1` has one encoding per tree, so the bytes are the
/// tree's canonical encoding. Staged, it is the shim's push in the shim's
/// ids; latched, the slot replaces it with the same tree in core ids and
/// that tree's encoding, which is what a full-tree reply serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadTree {
    pub bytes: Box<[u8]>,
    pub tree: Tree,
}

impl ReadTree {
    /// Read `bytes` as a full tree, rejecting it unless every rule of the
    /// page holds.
    pub fn read(bytes: Box<[u8]>) -> Result<Self, TreeError> {
        let tree = Tree::decode(&bytes)?;
        Ok(Self { bytes, tree })
    }
}

impl PendingTree {
    /// Check one `push_tree`'s envelope, copy its payload in, and read it.
    ///
    /// The checks run cheapest first, and none reads the payload until all
    /// of them passed: a payload over the bound is refused before the fd is
    /// touched, so a hostile `size` costs the core nothing. The payload is
    /// read last, from the core's own copy, so a writer that kept a mapping
    /// cannot change what was read. The serial moves only for a push that
    /// passed every check. The fd is the caller's and closes when the
    /// decoded request drops: the core "keeps nothing of the fd" (IDL).
    pub fn stage(&mut self, fd: &OwnedFd, size: u32, version: u32) -> Result<(), InvalidTree> {
        if size > MAX_TREE_BYTES {
            return Err(InvalidTree::OverBound { size });
        }
        if version <= self.last_serial {
            return Err(InvalidTree::SerialNotIncreasing {
                version,
                last: self.last_serial,
            });
        }
        // `fcntl_get_seals` fails on anything that is not a memfd, which is
        // what keeps the read below from reaching a FUSE file or a pipe; the
        // seals themselves are what keeps it from racing a writer.
        let seals = rustix::fs::fcntl_get_seals(fd).map_err(|_| InvalidTree::Unsealed)?;
        if !seals.contains(REQUIRED_SEALS) {
            return Err(InvalidTree::Unsealed);
        }
        let actual = rustix::fs::fstat(fd)
            .map_err(|err| InvalidTree::Unreadable(err.to_string()))?
            .st_size;
        let actual = u64::try_from(actual).unwrap_or(0);
        if actual < u64::from(size) {
            return Err(InvalidTree::Short { size, actual });
        }
        let mut bytes = vec![0u8; size as usize];
        let file = File::from(
            fd.try_clone()
                .map_err(|err| InvalidTree::Unreadable(err.to_string()))?,
        );
        file.read_exact_at(&mut bytes, 0)
            .map_err(|err| InvalidTree::Unreadable(err.to_string()))?;
        let tree = ReadTree::read(bytes.into_boxed_slice()).map_err(InvalidTree::Malformed)?;
        self.last_serial = version;
        self.staged = Some(tree);
        Ok(())
    }

    /// The staged tree, taken by the `commit` that latches it.
    pub fn take(&mut self) -> Option<ReadTree> {
        self.staged.take()
    }
}

/// What an admitted `observe_tree` delivered: the event to send (its fd is
/// the fresh sealed copy), and what the recorder states about it.
#[derive(Debug)]
pub(crate) struct ServedTree {
    pub ready: TreeReady,
    pub digest: ObservationDigest,
    /// The delta's base, `None` for a full tree.
    pub base: Option<u32>,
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
/// as a delta ([`TreeSlot::answer_scoped`]).
pub(crate) fn render_tree(
    slot: &TreeSlot,
    since_version: u32,
    served: &mut ServedVersions,
    scope: Option<NodeSelector>,
) -> Result<ServedTree, ServeTreeError> {
    let whole;
    let scoped;
    let (bytes, flags, base, version): (&[u8], TreeFlags, Option<u32>, u32) = match scope {
        None => {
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
        Some(node) => {
            scoped = slot
                .answer_scoped(since_version, served, node)
                .map_err(ServeTreeError::Ahead)?;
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
    served.record(version);
    Ok(ServedTree {
        ready: TreeReady {
            fd,
            size,
            version,
            flags,
        },
        digest,
        base,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::os::fd::AsFd;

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
        pending.stage(&sealed(bytes), bytes.len() as u32, serial)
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

    #[test]
    fn a_pushed_tree_is_copied_in_read_and_taken_once() {
        let mut pending = PendingTree::default();
        stage(&mut pending, &tree_bytes("one"), 1).unwrap();
        // A second push before the commit replaces the first.
        stage(&mut pending, &tree_bytes("two"), 2).unwrap();
        let taken = pending.take().unwrap();
        assert_eq!(&*taken.bytes, &tree_bytes("two")[..]);
        assert_eq!(taken.tree, Tree::decode(&tree_bytes("two")).unwrap());
        assert_eq!(pending.take(), None, "a commit takes the staged tree once");
    }

    #[test]
    fn only_size_bytes_are_copied_from_a_longer_memfd() {
        let mut pending = PendingTree::default();
        let tree = tree_bytes("exact");
        let mut longer = tree.clone();
        longer.extend_from_slice(b"and-trailing");
        pending
            .stage(&sealed(&longer), tree.len() as u32, 1)
            .unwrap();
        assert_eq!(&*pending.take().unwrap().bytes, &tree[..]);
    }

    #[test]
    fn every_invalid_tree_condition_is_refused_by_name() {
        let mut pending = PendingTree::default();
        let good = tree_bytes("x");
        let size = good.len() as u32;
        assert_eq!(
            pending.stage(&sealed(&good), MAX_TREE_BYTES + 1, 1),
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
            pending.stage(&memfd(&good, SealFlags::empty()), size, 6),
            Err(InvalidTree::Unsealed)
        );
        assert_eq!(
            pending.stage(
                &memfd(&good, SealFlags::SHRINK.union(SealFlags::GROW)),
                size,
                6
            ),
            Err(InvalidTree::Unsealed),
            "a memfd that can still be written is not sealed"
        );
        let (socket, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        assert_eq!(
            pending.stage(&OwnedFd::from(socket), 0, 6),
            Err(InvalidTree::Unsealed),
            "an fd that is not a memfd is refused before it is read"
        );
        assert_eq!(
            pending.stage(&sealed(&good), size + 1, 6),
            Err(InvalidTree::Short {
                size: size + 1,
                actual: u64::from(size)
            })
        );
        // P2.2.4: the payload must read. Not a tree at all, a tree cut
        // short, and a tree whose root is not a node of it.
        assert_eq!(
            stage(&mut pending, b"VTRE-not-a-tree", 6),
            Err(InvalidTree::Malformed(
                Tree::decode(b"VTRE-not-a-tree").unwrap_err()
            ))
        );
        assert!(matches!(
            stage(&mut pending, &good[..good.len() - 1], 6),
            Err(InvalidTree::Malformed(_))
        ));
        let mut rootless = good.clone();
        rootless[12] = 9;
        assert!(matches!(
            stage(&mut pending, &rootless, 6),
            Err(InvalidTree::Malformed(_))
        ));
        assert_eq!(
            pending.take().map(|t| t.bytes),
            Some(good.clone().into_boxed_slice()),
            "a refused push leaves the last good one staged"
        );
        // ... and the serial where the last good one put it.
        stage(&mut pending, &good, 6).unwrap();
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
