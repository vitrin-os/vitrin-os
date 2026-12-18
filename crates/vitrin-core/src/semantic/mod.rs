// SPDX-License-Identifier: MPL-2.0
//! Semantic trees: the core stores them and serves them, and does nothing
//! else to them (P2.1.6, issue #328).
//!
//! A shim normalizes its app's accessibility tree into the canonical_v1
//! payload `docs/protocol/12-semantic-nodes.md` specifies and stages it with
//! `vitrin_shim_surface.push_tree`; the core copies it in, latches it at the
//! next `commit`, and hands a sealed copy to any principal whose
//! `observe_tree` the enforcement chokepoint admits. Three pieces, one per
//! stage:
//!
//! - [`PendingTree`] is the shim side: one per surface, it checks a push's
//!   **envelope** (the IDL's `invalid_tree` conditions: the 16 MiB bound, a
//!   strictly increasing serial, a sealed fd at least `size` long), copies
//!   the bytes out of the memfd, and holds them until the commit.
//! - [`TreeSlot`] is the view side: one per realm's
//!   [`Scene`](crate::scene::Scene), it holds the committed tree and the
//!   view's version clock.
//! - [`render_tree`] is the serve side: an admitted `observe_tree`'s copy
//!   into a fresh sealed memfd, plus its B1 digest.
//!
//! # The core does not parse the payload
//!
//! Not the header, not one record. The payload's grammar is the shim's to
//! get right and every reader's to check (the page's validity rules end
//! "Readers check the rest"); what the core owns is that the bytes are
//! bounded, that they cannot change under it, and that what it serves is
//! exactly what was committed. A core that parsed would be a core with a
//! parser in the TCB for a format it has no reason to understand in E2.1,
//! and E2.2's structural work arrives with its own decision about where
//! that parser lives.
//!
//! # No authority code here, and none is wanted
//!
//! Serving a tree is a use of the `observe` verb, judged by
//! [`crate::enforcement::Chokepoint::enforce_use`] exactly as a capture is:
//! revocation, expiry, rate ceilings, `no_surface` and `consent_held` apply
//! to trees because trees go through the same gate, not because this module
//! asks. [`render_tree`] cannot refuse, cannot allow and cannot speak on the
//! wire, and the chokepoint's single-path test pins that it has exactly one
//! caller outside this module: the chokepoint, after admission.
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
//! current: one monotonic per-view counter (E2.3 defines what bumps it),
//! never reused within a session". Until E2.3 the only thing that bumps it
//! is a committed tree, so it counts the trees this view has committed:
//! the first is version 1, and 0 stays reserved for "no tree stored". The
//! counter lives in the slot, which lives in the realm's scene, which the
//! session never drops, so a shim that dies and comes back continues the
//! count rather than restarting it.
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
//! frame while `observe_tree` already sees the new tree. Joining the two
//! under one epoch is what E2.3 is for; until then the version says which
//! tree an observer holds, and nothing claims a tree and a frame are of the
//! same instant.

pub(crate) mod identity;
pub(crate) mod payload;

use std::fmt;
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;

use rustix::fs::SealFlags;
use vitrin_protocol::generated::vitrin_view::{events::TreeReady, TreeFlags};

use crate::recorder::ObservationDigest;

/// The payload bound (`docs/protocol/12-semantic-nodes.md`, "Bounds that
/// hold the core's memory"): 16 MiB. The only bound the core itself checks
/// in E2.1, because it is the one that holds the core's memory; the node,
/// state and property bounds are the reader's to check.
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
    staged: Option<Box<[u8]>>,
}

impl PendingTree {
    /// Check one `push_tree`'s envelope and copy its payload in.
    ///
    /// The checks run cheapest first, and none reads the payload until all
    /// of them passed: a payload over the bound is refused before the fd is
    /// touched, so a hostile `size` costs the core nothing. The fd is the
    /// caller's and closes when the decoded request drops: the core "keeps
    /// nothing of the fd" (IDL).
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
        self.last_serial = version;
        self.staged = Some(bytes.into_boxed_slice());
        Ok(())
    }

    /// The staged payload, taken by the `commit` that latches it.
    pub fn take(&mut self) -> Option<Box<[u8]>> {
        self.staged.take()
    }
}

/// One view's committed tree and its version clock. Lives in the realm's
/// [`Scene`](crate::scene::Scene), beside the pixels it describes.
#[derive(Debug, Default)]
pub(crate) struct TreeSlot {
    current: Option<Box<[u8]>>,
    /// The version of the last tree latched, and the clock the next one
    /// reads: never reset, so never reused within a session.
    clock: u32,
}

impl TreeSlot {
    /// Latch a committed tree. Returns its version, or `None` in the one
    /// case it cannot be given one: the clock is spent.
    ///
    /// That takes 2^32 committed trees on one view, which no session lives
    /// to see, and it is still answered rather than wrapped: a wrapped clock
    /// would reuse a version the IDL says is never reused, so the slot
    /// empties instead and serves the empty tree at version 0, which is
    /// true.
    pub fn latch(&mut self, tree: Box<[u8]>) -> Option<u32> {
        match self.clock.checked_add(1) {
            Some(next) => {
                self.clock = next;
                self.current = Some(tree);
                Some(next)
            }
            None => {
                self.current = None;
                None
            }
        }
    }

    /// The shim connection is gone: its tree goes with its pixels. The clock
    /// stays, so the next shim's first tree is a new version.
    pub fn clear(&mut self) {
        self.current = None;
    }

    /// What `observe_tree` serves for this view right now: the committed
    /// tree at its version, or the empty tree at version 0 when none is
    /// stored.
    pub fn snapshot(&self) -> TreeSnapshot<'_> {
        match &self.current {
            Some(bytes) => TreeSnapshot {
                bytes,
                version: self.clock,
            },
            None => TreeSnapshot {
                bytes: &EMPTY_TREE,
                version: 0,
            },
        }
    }
}

/// A borrowed view of one committed tree, what the chokepoint is handed
/// for an `observe_tree` exactly as it is handed a
/// [`RealmViewFrame`](crate::capture::RealmViewFrame) for a capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeSnapshot<'a> {
    pub bytes: &'a [u8],
    /// `tree_ready.version`: the view's version at which this tree was
    /// current, 0 for the empty tree served when none is stored.
    pub version: u32,
}

/// The serve side of an **admitted** `observe_tree`: copy the tree into a
/// fresh memfd sealed exactly as a capture's is, and digest the bytes the
/// observer will receive.
///
/// The copy goes through [`crate::capture::sealed_frame_memfd`] rather than
/// a second exporter, so "every byte that leaves this process for an
/// observer leaves as a sealed copy" stays one function's property. The
/// digest is taken over the same slice that is written, as
/// [`crate::capture::render_frame`]'s is, so the recorder's B1 entry and
/// the delivered tree cannot disagree.
pub(crate) fn render_tree(tree: TreeSnapshot<'_>) -> io::Result<(TreeReady, ObservationDigest)> {
    let size = u32::try_from(tree.bytes.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "a stored tree is over the payload bound",
        )
    })?;
    let digest = ObservationDigest::of(tree.bytes);
    let fd = crate::capture::sealed_frame_memfd(tree.bytes)?;
    Ok((
        TreeReady {
            fd,
            size,
            version: tree.version,
            flags: TreeFlags::default(),
        },
        digest,
    ))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::fd::AsFd;

    use rustix::fs::MemfdFlags;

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

    #[test]
    fn the_empty_tree_is_the_pages_worked_example() {
        assert_eq!(
            EMPTY_TREE,
            [0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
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
    fn a_pushed_tree_is_copied_in_and_taken_once() {
        let mut pending = PendingTree::default();
        pending.stage(&sealed(b"VTRE-one"), 8, 1).unwrap();
        // A second push before the commit replaces the first.
        pending.stage(&sealed(b"VTRE-two!"), 9, 2).unwrap();
        assert_eq!(pending.take().as_deref(), Some(&b"VTRE-two!"[..]));
        assert_eq!(pending.take(), None, "a commit takes the staged tree once");
    }

    #[test]
    fn only_size_bytes_are_copied_from_a_longer_memfd() {
        let mut pending = PendingTree::default();
        pending.stage(&sealed(b"VTRE-and-trailing"), 4, 1).unwrap();
        assert_eq!(pending.take().as_deref(), Some(&b"VTRE"[..]));
    }

    #[test]
    fn every_invalid_tree_condition_is_refused_by_name() {
        let mut pending = PendingTree::default();
        assert_eq!(
            pending.stage(&sealed(b"x"), MAX_TREE_BYTES + 1, 1),
            Err(InvalidTree::OverBound {
                size: MAX_TREE_BYTES + 1
            })
        );
        assert_eq!(
            pending.stage(&sealed(b"x"), 1, 0),
            Err(InvalidTree::SerialNotIncreasing {
                version: 0,
                last: 0
            }),
            "the first serial must be at least 1"
        );
        pending.stage(&sealed(b"x"), 1, 5).unwrap();
        assert_eq!(
            pending.stage(&sealed(b"x"), 1, 5),
            Err(InvalidTree::SerialNotIncreasing {
                version: 5,
                last: 5
            })
        );
        assert_eq!(
            pending.stage(&memfd(b"x", SealFlags::empty()), 1, 6),
            Err(InvalidTree::Unsealed)
        );
        assert_eq!(
            pending.stage(&memfd(b"x", SealFlags::SHRINK.union(SealFlags::GROW)), 1, 6),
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
            pending.stage(&sealed(b"abc"), 4, 6),
            Err(InvalidTree::Short { size: 4, actual: 3 })
        );
        // A refused push leaves the serial where the last good one put it.
        pending.stage(&sealed(b"y"), 1, 6).unwrap();
    }

    #[test]
    fn the_version_clock_survives_a_cleared_slot() {
        let mut slot = TreeSlot::default();
        assert_eq!(slot.latch(Box::from(&b"a"[..])), Some(1));
        assert_eq!(slot.latch(Box::from(&b"b"[..])), Some(2));
        assert_eq!(slot.snapshot().version, 2);
        slot.clear();
        assert_eq!(
            slot.snapshot(),
            TreeSnapshot {
                bytes: &EMPTY_TREE,
                version: 0
            },
            "a dead shim's tree is never served"
        );
        assert_eq!(
            slot.latch(Box::from(&b"c"[..])),
            Some(3),
            "the next shim's first tree is a new version, never a reused one"
        );
    }

    #[test]
    fn a_spent_clock_empties_the_slot_rather_than_wrapping() {
        let mut slot = TreeSlot {
            current: None,
            clock: u32::MAX - 1,
        };
        assert_eq!(slot.latch(Box::from(&b"last"[..])), Some(u32::MAX));
        assert_eq!(slot.latch(Box::from(&b"over"[..])), None);
        assert_eq!(slot.snapshot().version, 0);
        assert_eq!(slot.snapshot().bytes, &EMPTY_TREE);
    }

    #[test]
    fn render_tree_serves_a_sealed_copy_and_digests_what_it_sent() {
        let tree = TreeSnapshot {
            bytes: b"VTRE some payload",
            version: 7,
        };
        let (ready, digest) = render_tree(tree).unwrap();
        assert_eq!(ready.size, 17);
        assert_eq!(ready.version, 7);
        assert_eq!(ready.flags, TreeFlags::default());
        let seals = rustix::fs::fcntl_get_seals(ready.fd.as_fd()).unwrap();
        assert!(seals.contains(REQUIRED_SEALS.union(SealFlags::SEAL)));
        let mut back = vec![0u8; 17];
        File::from(ready.fd).read_exact_at(&mut back, 0).unwrap();
        assert_eq!(back, tree.bytes);
        assert_eq!(digest, ObservationDigest::of(tree.bytes));
    }
}
