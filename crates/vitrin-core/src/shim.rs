// SPDX-License-Identifier: MPL-2.0
//! The shim-facing protocol server (P1.3.4, issue #21): the core side of the
//! shim boundary — half of artifact A5's contract.
//!
//! [`ShimServer`] implements the server side of `vitrin_shim_session` and
//! `vitrin_shim_surface` exactly as `protocol/vitrin-v0.xml` pins them: the
//! `configure`-first bring-up, surface/seat minting under the watermark rule,
//! and the attach → damage → commit → `buffer_done`/`frame_done` frame loop.
//! Buffer path v0 is **shm/memfd copy-in** (plan decision D3): at commit the
//! core copies the attached buffer's pixels out of the shim's fd into
//! [`Scene::commit`] (the P1.3.3 seam) and owns its bytes from then on.
//! The dmabuf zero-copy path (P1.3.5) is layered on top through the
//! [`DmabufImporter`] seam: an embedder with a GPU passes an importer and a
//! `kind=dmabuf` commit is really imported (see [`crate::dmabuf`] for the
//! mechanics — allowlist, hostile-fd probe, failure detection, deferred
//! release); an embedder without one (headless, CI) passes `None` and every
//! dmabuf commit takes the protocol's designed fallback path
//! (`buffer_done(import_failed)` — the shim re-attaches as shm). This server
//! stays the one policy site either way: it maps the importer's typed
//! outcomes onto the wire's dispositions at the same single commit site
//! that resolves shm.
//!
//! # Atomicity (Wayland's double-buffered state model)
//!
//! `attach` and `damage` mutate **pending** state only; nothing the
//! compositor composites changes until `commit` latches the pending state
//! wholesale. Partial state is unrepresentable in the composited output by
//! construction: the scene sees exactly one [`Scene::commit`] per shim
//! `commit`, with bytes fully copied in before the call, in the same
//! single-threaded dispatch. There is no window in which a redraw could
//! observe half of frame N and half of frame N+1.
//!
//! # Decisions this task settles (documented per issue #21)
//!
//! - **`damage` (or `commit`) without any prior `attach` is `bad_order`**,
//!   log-and-close. This is the IDL's own razor ("against a surface that has
//!   *never been attached*"): pending damage is meaningless with no buffer
//!   to scope it to, and a correct shim can always avoid it. After the first
//!   attach, `damage`+`commit` with no *pending* attach is the legal repaint
//!   ("re-presents the current buffer with the new damage").
//! - **Buffer-size change mid-stream is legal.** Every `attach` carries its
//!   own geometry and is validated independently against its own fd; at
//!   commit the new size replaces the old wholesale, and the scene
//!   letterboxes/center-crops a mismatched size at 1:1 (the P1.3.3
//!   decision). The IDL never freezes a surface's size — deliberately so:
//!   `vitrin_shim_session.configure` says a version-1 core "may letterbox a
//!   fixed-size buffer instead of re-configuring", which presumes attaches
//!   whose size differs from the view are representable mid-stream. A
//!   mid-resize app therefore never dies for racing a configure.
//!
//! # Hostile-shim posture
//!
//! The shim is **outside the TCB**: every message and every fd is validated
//! before use, and every violation funnels into one of two existing kill
//! paths — no third policy layer:
//!
//! - Transport-level misbehavior (fd bombs, oversized frames, slow readers)
//!   never reaches this module: `vitrin-ipc` classifies it into
//!   [`DisconnectReason`](vitrin_ipc::DisconnectReason) and the connection
//!   source removes itself (the P1.2.3 funnel, reused wholesale).
//! - Protocol-level violations — the IDL's named log-and-close conditions
//!   (`invalid_buffer`, `bad_order`, `already_initialized`) plus the generic
//!   object-graph violations every class shares (unknown ids, watermark
//!   breaches, unknown opcodes, malformed payloads), plus the documented
//!   per-connection resource bounds (the conventions' live-object cap,
//!   [`MAX_LIVE_SURFACES`], and the bound on unanswered commits,
//!   [`MAX_OWED_FRAME_DONES`]; both fatal `resource_exhausted`) — surface as
//!   [`ShimViolation`]. Shim connections carry **no fatal-error event** (the
//!   IDL: "a shim that violates the protocol is logged and its connection
//!   closed"), so the embedder logs the violation and closes the connection,
//!   with no goodbye on the wire — the same conclusion the transport layer
//!   reached for its own violations.
//!
//! Defensive validation of an attached memfd (all before any byte is
//! trusted): the fd must actually be shmem-backed (`F_GET_SEALS` succeeds —
//! the kernel implements it only for memfd/tmpfs/hugetlb files, so a
//! hostile shim cannot substitute a regular file on a FUSE mount or slow
//! storage whose reads would block the single-threaded core loop; the
//! probe is purely in-kernel, so it is safe *before* `fstat`, which on a
//! hostile FUSE fd could itself block), nonzero dimensions, `stride >=
//! width * 4`, and fd size at least `stride * height` — all in 128-bit
//! math, so wire-derived `u32` geometry can never wrap a check (the
//! [`scene`](crate::scene) overflow precedent). Shim buffers remain
//! deliberately unsealed — version 1 demands no seals, the probe only
//! requires the fd to be seal-*capable* — so the copy itself uses `pread`
//! bounded by the validated geometry — never `mmap` — and a shim that
//! shrinks its memfd after attach produces a clean short-read error at
//! commit (`invalid_buffer`, log-and-close), not a `SIGBUS` in the TCB. A buffer too large for the
//! renderer's limits ([`MAX_SURFACE_DIM`]/[`MAX_SURFACE_BYTES`] — also the
//! defense against sparse-memfd allocation bombs) takes the *recoverable*
//! `buffer_done(too_large)` path the IDL defines, not a kill. Both
//! version-1 formats (xrgb8888/argb8888) are supported by the copy-in
//! converter, so `format_unsupported` is unreachable on the shm arm until a
//! format appends.
//!
//! An attached **dmabuf** fd is validated by the path that will actually
//! touch it, and only there: at attach the core stages the fd untouched (no
//! syscall — even `fstat` can block on a hostile fd), and at commit the
//! importer, if one is present, runs the non-blocking fdinfo authenticity +
//! size probe before its first driver call (the `F_GET_SEALS` analogue —
//! [`crate::dmabuf`]'s module docs carry the full argument). A core without
//! an importer never touches the fd at all and answers the designed
//! `import_failed` fallback. An fd lie the probe catches is the same
//! `invalid_buffer` log-and-close as the shm arm's; a genuine import
//! failure (either failure time — EGL rejection or first-render, collapsed
//! by the importer's probe composite) is the recoverable
//! `buffer_done(import_failed)` fallback event, never a silent black frame.
//!
//! # Zero-copy release semantics (P1.3.5)
//!
//! A successfully imported dmabuf is **retained**: the GPU samples the
//! client's buffer at every composite, so its `buffer_done(released)` is
//! deferred until the next successful commit replaces it (or the connection
//! dies, where no event exists) — the IDL's "at GPU-done under dmabuf
//! passthrough", proven by the importer's synchronous replacement/retire
//! sync. Re-attaching the retained cookie is `bad_order` (its ownership has
//! not returned). Failure dispositions stay prompt even while an earlier
//! buffer is retained — the deadlock-free reading of the IDL's two timing
//! regimes; see [`crate::dmabuf`]. The per-server [`CopyMeter`] instruments
//! the whole claim: the shm arm records exactly one client-pixel copy per
//! commit, the dmabuf arm records none.
//!
//! # Frame pacing (`frame_done`)
//!
//! The server is deliberately **time-agnostic**: a `commit` queues exactly
//! one owed `frame_done` (FIFO, per the IDL "at most one outstanding per
//! commit"), and the embedder calls [`ShimServer::presented`] when the
//! committed content has actually been presented — after the composite
//! completes on the headless path ("or, headless, after it would have
//! been"), at the host frame callback in nested mode. That is what relays
//! the *true* display cadence to the shim (PRD Doc 2 §4.4) instead of
//! letting the app render blind. A commit whose attached buffer failed
//! (`buffer_done` with a failure status) still receives its `frame_done`,
//! per the IDL — the app's pacing loop never stalls on a rejected buffer.
//!
//! # Wiring
//!
//! Fully wired. [`crate::session::start_realm`] forks the realm's shim,
//! sends `configure` on the still-blocking socketpair, and registers the
//! connection as a `vitrin_ipc::ConnectionSource`; `session::dispatch_shim`
//! then drives [`ShimServer::handle_message`] against the backend's scene,
//! and `RealmLifecycle` owns the process from fork to grave. The path is
//! exercised end to end by `session`'s own tests, which really fork
//! `vitrin-mock-shim` (the permanent fixture) and run a whole paced session
//! over the real event loop.
//!
//! **The runtime loop coalesces; the reference wiring in
//! [`crate::backend::headless`]'s test does not, and must not be copied.**
//! That harness composites synchronously inside the per-message dispatch
//! (one redraw per commit), which is exactly what the pacing test needs but
//! would hand a hostile shim CPU amplification: after one legal attach, a
//! repaint `commit` is a 12-byte message, so redrawing per commit buys a
//! full-output composite per 12 wire bytes. The runtime instead marks the
//! scene dirty when a commit latches and does at most one redraw +
//! [`presented`] per loop iteration, in `session::post_dispatch`.
//! `ShimServer` is built for that shape — [`wants_presentation`] is the
//! embedder's cue, and one [`presented`] call drains every owed
//! `frame_done` at once, so pacing is untouched and only the composites are
//! coalesced.
//!
//! [`presented`]: ShimServer::presented
//! [`wants_presentation`]: ShimServer::wants_presentation

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::time::Instant;

use vitrin_ipc::{Closer, Message, ReceivedFd, TransportError};
use vitrin_protocol::error::DecodeError;
use vitrin_protocol::generated::vitrin_shim_session as session;
use vitrin_protocol::generated::vitrin_shim_surface as shim_surface;
use vitrin_protocol::generated::vitrin_view::{Format, RowsFailure};

use crate::dmabuf::{CopyMeter, DmabufImporter, DmabufSpec, ImportDenied};
use crate::rows::{AskedRows, Asks, BadAnswer, RowsEnd};
use crate::scene::{DamageRect, Scene, SurfaceContent, BYTES_PER_PIXEL};
use crate::semantic::worker::{CommitTree, Reader};
use crate::semantic::{LatchBase, Prepared, StagedTree};

/// The shim-session bootstrap object: implicit object 1 on a shim
/// connection, never created by a message (conventions section 3).
pub(crate) const SHIM_SESSION_ID: u32 = 1;

/// Top of the client-allocated object-id range; ids above it are reserved
/// to the server (conventions section 3, unused in version 0).
const CLIENT_ID_MAX: u32 = 0xfeff_ffff;

/// Renderer per-dimension limit. A committed buffer wider or taller than
/// this takes the recoverable `buffer_done(too_large)` path (the IDL's
/// "buffer exceeds the renderer's limits"). 16384 matches the common GPU
/// max-texture-size the dmabuf path (P1.3.5) will inherit.
pub(crate) const MAX_SURFACE_DIM: u32 = 16384;

/// Renderer total-size limit: the copy-in allocation cap. Without it a
/// hostile shim could attach a sparse memfd declaring gigantic (but
/// size-consistent — `ftruncate` allocates nothing) geometry and make the
/// copy-in allocate unbounded memory inside the TCB. 128 MiB admits an
/// 8K xrgb8888 buffer (7680 x 4320 x 4 ≈ 127 MiB) with the same
/// recoverable `too_large` disposition, never a kill.
pub(crate) const MAX_SURFACE_BYTES: u128 = 128 * 1024 * 1024;

/// Cap on live surfaces per shim connection — the conventions' documented
/// per-connection live-object cap (fatal `resource_exhausted`), applied to
/// the one object class a shim can mint without bound. Version 1 defines no
/// destructors, so every `create_surface` is a permanent per-connection
/// allocation: a `SurfaceState` (heap) plus, via a staged attach, up to one
/// retained buffer fd. Without a cap a hostile shim streaming 12-byte
/// `create_surface` frames grows core memory O(messages) and can drive the
/// whole process to EMFILE by staging one fd per surface — so the cap
/// bounds both at O(1). Version 1 composites a single-maximized layout;
/// 16 is generous headroom for any legitimate multi-surface shim.
pub(crate) const MAX_LIVE_SURFACES: usize = 16;

/// Cap on commits whose `frame_done` has not been sent yet — fatal
/// `resource_exhausted`, like [`MAX_LIVE_SURFACES`].
///
/// The core owes one `frame_done` per commit and can only send them when an
/// output frame completes, so a shim that commits without waiting grows this
/// queue for as long as the output stays quiet (GHSA-m327-vrg8-qjjc). The
/// transport's per-dispatch receive budget slows that growth and does not
/// bound it.
///
/// The value is the depth of the outbox those events leave through: one
/// presentation could not deliver more than that anyway. A compliant shim
/// paces on `frame_done` and is owed one (the reference shim forwards nothing
/// while a commit is unanswered), or one per live surface.
pub(crate) const MAX_OWED_FRAME_DONES: usize = vitrin_ipc::MAX_OUTBOX_FRAMES;

/// Cap on pending damage rectangles retained verbatim between commits.
/// Damage is a hint the core may over-approximate, so rectangles past the
/// cap are folded into a running bounding box instead of growing the Vec —
/// a shim streaming damage forever without committing pins O(1) memory,
/// not O(messages).
const MAX_DAMAGE_RECTS: usize = 64;

/// A protocol violation by the shim: one of the IDL's named log-and-close
/// conditions, or a generic object-graph violation every connection class
/// shares. Always connection-fatal — the embedder logs it (the variant
/// names match the IDL's condition vocabulary so the core log is greppable
/// against the spec) and closes the connection without a wire goodbye
/// (shim connections have no fatal-error event).
#[derive(Debug)]
pub(crate) enum ShimViolation {
    /// `invalid_buffer`: attach geometry inconsistent with the fd's actual
    /// size, a zero dimension, a stride below `width * 4`, or a copy-in
    /// read that failed because the fd lied (e.g. shrunk after attach).
    InvalidBuffer(String),
    /// `bad_order`: damage/commit against a never-attached surface, or
    /// re-attaching a dmabuf `buffer_id` that has not yet received its
    /// `buffer_done`.
    BadOrder(&'static str),
    /// `already_initialized`: a second `get_seat` on the session.
    AlreadyInitialized,
    /// `resource_exhausted`: a documented per-connection resource bound was
    /// breached — the live-object cap ([`MAX_LIVE_SURFACES`]) or the
    /// unanswered-commit cap ([`MAX_OWED_FRAME_DONES`]). A
    /// denial-of-service confinement, not a semantic judgement
    /// (conventions error taxonomy).
    ResourceExhausted(&'static str),
    /// `invalid_object`: unknown/foreign object id, or a `new_id` at or
    /// below the watermark / outside the client range.
    InvalidObject {
        object_id: u32,
        detail: &'static str,
    },
    /// An opcode the target object's interface does not define (includes
    /// any request on the events-only `vitrin_shim_seat`).
    UnknownOpcode { object_id: u32, opcode: u8 },
    /// The frame did not decode as the selected message (bad enum value,
    /// truncated payload, fd-count contradiction, ...).
    Malformed(DecodeError),
    /// `invalid_tree` (since 2): a `push_tree` or `push_rows` the IDL refuses -- over the
    /// size bound, a serial that does not increase strictly, an unsealed fd
    /// or one shorter than `size`, or (since P2.2.4) a payload that breaks a
    /// rule of the full-tree grammar ([`crate::semantic::InvalidTree`] names
    /// which).
    InvalidTree(crate::semantic::InvalidTree),
}

impl fmt::Display for ShimViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShimViolation::InvalidBuffer(detail) => write!(f, "invalid_buffer: {detail}"),
            ShimViolation::BadOrder(detail) => write!(f, "bad_order: {detail}"),
            ShimViolation::AlreadyInitialized => {
                write!(f, "already_initialized: second get_seat on the session")
            }
            ShimViolation::ResourceExhausted(detail) => {
                write!(f, "resource_exhausted: {detail}")
            }
            ShimViolation::InvalidObject { object_id, detail } => {
                write!(f, "invalid_object: id {object_id}: {detail}")
            }
            ShimViolation::UnknownOpcode { object_id, opcode } => {
                write!(f, "unknown opcode {opcode} on object {object_id}")
            }
            ShimViolation::Malformed(e) => write!(f, "malformed message: {e}"),
            ShimViolation::InvalidTree(detail) => write!(f, "invalid_tree: {detail}"),
        }
    }
}

impl From<BadAnswer> for ShimViolation {
    fn from(e: BadAnswer) -> Self {
        match e {
            BadAnswer::NotAsked => {
                ShimViolation::BadOrder("an answer to no request_rows that is unanswered")
            }
            BadAnswer::Invalid(why) => ShimViolation::InvalidTree(why),
        }
    }
}

impl From<DecodeError> for ShimViolation {
    fn from(e: DecodeError) -> Self {
        ShimViolation::Malformed(e)
    }
}

/// Why [`ShimServer::handle_message`] gave up on the connection: either the
/// shim violated the protocol (log and close — the shim-class analogue of
/// the transport's [`DisconnectReason`](vitrin_ipc::DisconnectReason)
/// funnel) or sending an event hit a terminal transport condition (the
/// existing P1.2.3 policy already covers it: the event-loop source observes
/// the sticky state and removes the connection).
#[derive(Debug)]
pub(crate) enum ShimFault {
    Violation(ShimViolation),
    Transport(TransportError),
}

impl fmt::Display for ShimFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShimFault::Violation(v) => write!(f, "shim protocol violation: {v}"),
            ShimFault::Transport(e) => write!(f, "transport: {e}"),
        }
    }
}

impl From<ShimViolation> for ShimFault {
    fn from(v: ShimViolation) -> Self {
        ShimFault::Violation(v)
    }
}

impl From<TransportError> for ShimFault {
    fn from(e: TransportError) -> Self {
        ShimFault::Transport(e)
    }
}

/// What the core announces in `configure`: the realm identity assigned at
/// fork (informational — the shim can never assert it) and the realm-view
/// geometry the shim advertises to its app.
pub(crate) struct ShimConfig {
    pub realm: String,
    /// **The output's geometry, not the size the app is told** (issue #304).
    /// `configure` carries [`crate::view::ViewGeometry::usable`] — the output
    /// minus the rows the core reserves for the trusted band and, when
    /// `--status` is on, the status strip. Holding the whole geometry rather
    /// than the already-subtracted pair is what stops this struct becoming a
    /// second place the inset is computed: there is exactly one subtraction and
    /// it is `ViewGeometry`'s.
    pub geom: crate::view::ViewGeometry,
}

/// A staged (pending) buffer: the decoded `attach`, fd owned until the
/// commit that consumes it (or the supersede/teardown that releases it).
struct PendingBuffer {
    buffer_id: u32,
    fd: ReceivedFd,
    kind: shim_surface::Kind,
    format: Format,
    width: u32,
    height: u32,
    stride: u32,
}

/// A `commit` whose tree is being read.
struct HeldCommit {
    surface_id: u32,
    /// The tree, until it goes to the worker: a commit whose predecessor's
    /// tree has not been presented yet keeps it here.
    waiting: Option<(StagedTree, LatchBase)>,
}

/// The closer `msg`'s fd belongs to, taken before `decode` consumes the fd so
/// that the decoded one can be guarded again. A message without an fd gets an
/// unused closer, and its `decode` fails.
fn closer_of(msg: &Message) -> Closer {
    msg.fd.as_ref().map(ReceivedFd::closer).unwrap_or_default()
}

/// Per-surface protocol state: the double-buffered pending set.
#[derive(Default)]
struct SurfaceState {
    /// Whether any `attach` was ever received — the `bad_order` razor for
    /// `damage`/`commit` (see the module docs' settled decision).
    ever_attached: bool,
    pending_buffer: Option<PendingBuffer>,
    pending_damage: Vec<DamageRect>,
    /// The semantic tree staged by `push_tree` (P2.1.6): double-buffered
    /// like the buffer and the damage, latched by the same `commit`.
    pending_tree: crate::semantic::PendingTree,
    /// The producer `set_tree_source` named for the next `push_tree`
    /// (P2.5.5), until that push takes it.
    next_tree_source: Option<shim_surface::TreeSource>,
    /// The producer named for the staged tree, latched with it.
    staged_tree_source: Option<shim_surface::TreeSource>,
    /// `mark_described` arrived since the last commit: the next one's content
    /// is described by the tree current after it.
    pending_described: bool,
}

/// What this connection's latched trees came from, by the producer the shim
/// named with `set_tree_source` (P2.5.5): trees latched, and the nodes they
/// held. Accounting only -- nothing granted, refused or served reads it. The
/// recorder's `tree_sources` entry journals it when the realm ends, which is
/// how ★P2.5.5's gate proves zero bridge-sourced nodes reached the served
/// tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TreeSourceCounts {
    pub bridge_trees: u64,
    pub bridge_nodes: u64,
    pub native_trees: u64,
    pub native_nodes: u64,
    /// Trees pushed with no `set_tree_source` before them.
    pub unstated_trees: u64,
    pub unstated_nodes: u64,
}

impl TreeSourceCounts {
    fn add(&mut self, source: Option<shim_surface::TreeSource>, nodes: usize) {
        let nodes = nodes as u64;
        let (trees, total) = match source {
            Some(shim_surface::TreeSource::Bridge) => {
                (&mut self.bridge_trees, &mut self.bridge_nodes)
            }
            Some(shim_surface::TreeSource::Native) => {
                (&mut self.native_trees, &mut self.native_nodes)
            }
            None => (&mut self.unstated_trees, &mut self.unstated_nodes),
        };
        *trees += 1;
        *total += nodes;
    }
}

/// The zero-copy buffer the core is currently holding (P1.3.5): a
/// successfully imported dmabuf whose `buffer_done(released)` is deferred
/// until content replaces it (the module docs' release semantics). One per
/// server, mirroring the scene's single content slot — but tagged with its
/// surface so the deferred event reaches the right object.
struct RetainedDmabuf {
    surface_id: u32,
    buffer_id: u32,
}

/// The per-connection shim protocol server. One instance per shim
/// connection; single-threaded, driven by decoded [`Message`]s from the
/// connection's event source and by the embedder's presentation cadence.
pub(crate) struct ShimServer {
    config: ShimConfig,
    /// Highest object id allocated on this connection (starts at the
    /// bootstrap id); every `new_id` must exceed it — strictly increasing,
    /// never reused (conventions 3.1).
    watermark: u32,
    /// Surface object id → protocol state. `BTreeMap` so iteration (and
    /// hence log output) is deterministic.
    surfaces: BTreeMap<u32, SurfaceState>,
    /// The single seat object, once minted (`get_seat`): the address
    /// [`deliver_seat_event`](Self::deliver_seat_event) encodes routed
    /// input toward (P1.3.7). The mint and its `already_initialized` rule
    /// are session protocol served here; the shim-side replay is P1.6.3.
    seat_id: Option<u32>,
    /// Surface ids of commits whose `frame_done` is still owed, in commit
    /// order (FIFO-correlated per the IDL). Drained by [`presented`], and at
    /// most [`MAX_OWED_FRAME_DONES`] long.
    ///
    /// [`presented`]: Self::presented
    owed_frame_dones: VecDeque<u32>,
    /// The retained zero-copy buffer, if any (P1.3.5): its
    /// `buffer_done(released)` is owed at replacement. The importer holds
    /// the matching GPU texture; this is the protocol-side half.
    retained_dmabuf: Option<RetainedDmabuf>,
    /// Zero-copy instrumentation: every core-side CPU copy of client
    /// pixels (the shm copy-in — the only such site) is recorded here.
    copy_meter: CopyMeter,
    /// Whether a latched buffer has held anything but black
    /// ([`Self::has_shown_something`]).
    shown: bool,
    /// What the trees latched on this connection came from (P2.5.5).
    tree_sources: TreeSourceCounts,
    /// Reads this connection's trees off the event loop.
    tree_reader: Reader<CommitTree>,
    /// The commit waiting for its tree, if one is. While it waits, nothing
    /// this shim sends may be handled ([`Self::commit_in_hand`]).
    held_commit: Option<HeldCommit>,
    /// A latched tree has not been presented yet, so the next one waits.
    tree_unpresented: bool,
    /// The surface whose tree the realm's view has: the one asked for rows of
    /// it (P2.5.7).
    tree_surface: Option<u32>,
    /// The rows this shim was asked for and owes.
    rows: Asks,
    /// The `selection` answer this shim sent and the runtime has not yet
    /// drained (WS-E.2.1, issue #213).
    ///
    /// Parked here rather than acted on inside [`Self::handle_message`] for the
    /// reason every other cross-cutting effect in this server is: this type
    /// knows about one connection's object graph and nothing about the clipboard
    /// slot, the realm registry or the recorder. The runtime drains it with
    /// [`Self::take_selection_answer`] on the same turn, and a second answer
    /// before that drain replaces the first — a shim that answers twice is
    /// answering a question that was asked once.
    selection_answer: Option<SelectionAnswer>,
    /// The `pointer_constraint` ask this shim sent and the runtime has not yet
    /// drained (WS-E.4.2, issue #222).
    ///
    /// Parked for exactly the reason [`Self::selection_answer`] is: this type
    /// knows about one connection's object graph and nothing about the realm
    /// registry, the scene, or the router that holds the constraint table. The
    /// runtime drains it with [`Self::take_pointer_constraint_ask`] on the same
    /// turn, and a second ask before that drain replaces the first — which is
    /// the same answer the table itself gives a second ask, so the two cannot
    /// disagree about which one won.
    pointer_constraint_ask: Option<crate::input::PointerConstraintAsk>,
    /// The `idle_inhibit` request this shim sent and the runtime has not yet
    /// drained (D-042, issue #306).
    ///
    /// Parked for the reason its two siblings above are: this type knows about
    /// one connection's object graph and nothing about the realm registry, the
    /// blank's activity clock, or the table that records which realms are
    /// holding an inhibit. A second ask before the drain replaces the first,
    /// which is exactly what the table itself does with a second ask — the
    /// message is level-triggered, so the later one is the whole truth and the
    /// earlier one has nothing left to say.
    idle_inhibit_ask: Option<crate::backend::blank::IdleInhibitAsk>,
}

/// One shim's answer to a `request_selection`, waiting for the runtime.
///
/// **No `Debug`, deliberately.** It carries an app's own bytes, and the whole
/// point of [`crate::clipboard::ClipboardContent`]'s hand-written `Debug` is
/// undone if the value on its way there prints itself into a panic message
/// first. Nothing in the core formats this type; the runtime moves it into the
/// slot, which is where the secrecy contract picks it up.
pub(crate) struct SelectionAnswer {
    pub serial: u32,
    pub status: session::SelectionStatus,
    pub mime: String,
    pub data: String,
}

impl ShimServer {
    pub fn new(config: ShimConfig) -> Self {
        Self {
            config,
            watermark: SHIM_SESSION_ID,
            surfaces: BTreeMap::new(),
            seat_id: None,
            owed_frame_dones: VecDeque::new(),
            retained_dmabuf: None,
            copy_meter: CopyMeter::default(),
            shown: false,
            tree_sources: TreeSourceCounts::default(),
            tree_reader: Reader::in_place(),
            held_commit: None,
            tree_unpresented: false,
            tree_surface: None,
            rows: Asks::new(),
            selection_answer: None,
            pointer_constraint_ask: None,
            idle_inhibit_ask: None,
        }
    }

    /// Read what this connection sends on threads of its own from now on, its
    /// trees on one and the rows it hands over on another, and have `waker` ask
    /// for a turn when something is ready, for
    /// [`finish_reading`](Self::finish_reading).
    ///
    /// Every embedder that serves more than this one connection must call
    /// this: without it a payload is read in place, for as long as the
    /// shim's payload takes.
    pub fn read_on_threads(&mut self, waker: vitrin_ipc::Waker) {
        self.tree_reader.use_thread(waker.clone());
        self.rows.read_on_a_thread(waker);
    }

    /// What this shim was asked for and owes (P2.5.7).
    pub fn rows(&mut self) -> &mut Asks {
        &mut self.rows
    }

    /// Ask the shim for rows of the container `key` of the view's tree
    /// (`vitrin_shim_surface.request_rows`), or say why it is asked nothing.
    pub fn ask_for_rows<F>(
        &mut self,
        key: &[u8],
        asked: AskedRows,
        now: Instant,
        send: &mut F,
    ) -> Result<(), (AskedRows, RowsFailure)>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let Some(surface_id) = self.tree_surface else {
            return Err((asked, RowsFailure::Gone));
        };
        let event = self.rows.ask(key, asked, now)?;
        // A send that fails ends the connection, and that ends every ask.
        if let Err(err) = send(&event.encode(surface_id)) {
            tracing::debug!(%err, "a request for rows did not reach the shim");
        }
        Ok(())
    }

    /// Whether a `commit` is waiting for its tree. Until
    /// [`finish_commit`](Self::finish_commit) has latched it, the embedder
    /// must not hand over the shim's next message: that message was sent
    /// after the commit and may not take effect before it.
    pub fn commit_in_hand(&self) -> bool {
        self.held_commit.is_some()
    }

    /// Whether this realm has put anything on the screen: a commit has latched
    /// a buffer that is not black from edge to edge. Once true, always true.
    ///
    /// What [`crate::lifecycle`] asks to tell a realm that died in bring-up
    /// from one that died in use (issue #284). "Has a surface" does not answer
    /// that. The shim draws its output before its app has a window, so the
    /// first buffer of every realm is a black one the app had no part in: with
    /// an app that never connected, measured 16 ms after the shim came up. An
    /// app that has only ever drawn black counts as having shown nothing, and
    /// to the human in front of it that is what it has shown.
    ///
    /// The pixels of a zero-copy buffer are never read, so one that was
    /// imported counts as something shown.
    pub fn has_shown_something(&self) -> bool {
        self.shown
    }

    /// What this connection's latched trees came from (P2.5.5).
    pub fn tree_sources(&self) -> TreeSourceCounts {
        self.tree_sources
    }

    /// Take this shim's pending `selection` answer, if it sent one.
    pub fn take_selection_answer(&mut self) -> Option<SelectionAnswer> {
        self.selection_answer.take()
    }

    /// Take this shim's pending `pointer_constraint` ask, if it sent one
    /// (WS-E.4.2, issue #222). The sibling of [`Self::take_selection_answer`],
    /// drained on the same turn by the same dispatch path.
    pub fn take_pointer_constraint_ask(&mut self) -> Option<crate::input::PointerConstraintAsk> {
        self.pointer_constraint_ask.take()
    }

    /// Take this shim's pending `idle_inhibit` ask, if it sent one (D-042,
    /// issue #306). The third sibling of [`Self::take_selection_answer`],
    /// drained on the same turn by the same dispatch path.
    pub fn take_idle_inhibit_ask(&mut self) -> Option<crate::backend::blank::IdleInhibitAsk> {
        self.idle_inhibit_ask.take()
    }

    /// Send `vitrin_shim_session.pointer_constraint_state` — the core's verdict
    /// on one `pointer_constraint` ask, and its running state afterwards
    /// (WS-E.4.2, issue #222).
    ///
    /// **Addressed to the session object, never the seat.** That is a second,
    /// independent reason the pair lives on `vitrin_shim_session`: a shim that
    /// asks for a lock before it has processed `get_seat` still gets its
    /// answer, because the answer does not need a seat to have a destination.
    ///
    /// **Not a terminal reply.** Conventions 6.1's exactly-one-terminal rule
    /// does not apply: a constraint's state changes for reasons the shim never
    /// asked about — the human switched realms, a consent card went up — so
    /// binding the answer 1:1 to the ask would leave an app locked with no
    /// message that could ever tell it otherwise. That is the latch this design
    /// exists to prevent.
    pub fn send_pointer_constraint_state<F>(
        &self,
        serial: u32,
        state: session::PointerConstraintStatus,
        send: &mut F,
    ) -> Result<(), TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        send(&session::events::PointerConstraintState { serial, state }.encode(SHIM_SESSION_ID))
    }

    /// Send `vitrin_shim_session.request_selection` — the first half of the
    /// human's cross-realm copy gesture (WS-E.2.1, issue #213).
    ///
    /// **The core pulls.** This is sent only because a human at the physical
    /// keyboard pressed the promote chord while the output was bound to this
    /// realm; there is no message by which a shim can offer a selection unasked,
    /// and the serial is what makes a superseded gesture's answer discardable.
    pub fn send_request_selection<F>(&self, serial: u32, send: &mut F) -> Result<(), TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        send(&session::events::RequestSelection { serial }.encode(SHIM_SESSION_ID))
    }

    /// Send `vitrin_shim_session.offer_selection` — the second half, a separate
    /// later physical act (WS-E.2.1, issue #213).
    ///
    /// The core never sends this with an empty slot, so a shim receiving it
    /// always has something to install. It installs it as its app's ordinary
    /// selection and does **not** paste: the human still presses their app's own
    /// paste key.
    pub fn send_offer_selection<F>(
        &self,
        mime: &str,
        data: &str,
        send: &mut F,
    ) -> Result<(), TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        send(
            &session::events::OfferSelection {
                mime: mime.to_owned(),
                data: data.to_owned(),
            }
            .encode(SHIM_SESSION_ID),
        )
    }

    /// The client-pixel copy instrumentation (P1.3.5): tests assert the shm
    /// path copies exactly once per commit and the dmabuf path never; the
    /// M1.5 perf report reads the same numbers.
    ///
    /// Test-only today, and narrowly so: the meter itself is maintained on
    /// every commit the runtime handles: only this *reader* has no runtime
    /// caller, until the M1.5 perf report grows one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn copy_meter(&self) -> &CopyMeter {
        &self.copy_meter
    }

    /// Send `vitrin_shim_session.configure` — the core's first message on a
    /// shim connection, guaranteed to precede the processing of any shim
    /// request. Call once, immediately after establishing the connection
    /// and before dispatching anything the shim sent.
    ///
    /// **It carries the USABLE view, not the output size** (issue #304). The
    /// IDL calls this argument "the realm-view size the shim advertises to its
    /// app", and the app's view really is the output minus the rows the core
    /// keeps: the trusted band always, the status strip when `--status` is on.
    /// Sending the output size is what made the app lay out for rows that were
    /// then overdrawn — the fourth of the five sites #304 threads, and the only
    /// one that is observable off this machine. No wire change: the argument,
    /// its type and its description are untouched; only the number is now
    /// true.
    pub fn send_configure<F>(&self, send: &mut F) -> Result<(), TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let (width, height) = self.config.geom.usable();
        let configure = session::events::Configure {
            realm: self.config.realm.clone(),
            width,
            height,
        };
        send(&configure.encode(SHIM_SESSION_ID))
    }

    /// **Re-send `configure` at a new realm-view size**, updating this
    /// server's record of what the shim was told (WS-E.1.4, issue #210).
    ///
    /// The IDL says `configure` "may be re-sent when the view resizes",
    /// and this is the core finally doing it: a realm in the fullscreen
    /// arrangement has its view size track the output's, so it is
    /// re-configured on entering that arrangement and again on every later
    /// output resize. A realm in the windowed arrangement is never
    /// re-configured at all — the core imposes no size and `Scene::compose`
    /// letterboxes whatever the app keeps committing.
    ///
    /// Returns `Ok(false)` and sends **nothing** when the size is
    /// unchanged. That is not an optimization: a re-sent `configure` makes
    /// a shim re-mode its output and re-configure its toplevel, which a
    /// real app answers with a fresh buffer, so sending one per redundant
    /// request would let a holder drive an app's resize loop at its
    /// max_event_rate.
    ///
    /// The realm identity is never re-stated to a different value — it is
    /// assigned at fork and this only ever carries the same string back —
    /// so nothing a shim could have cached about who it is can change here.
    pub fn reconfigure<F>(
        &mut self,
        geom: crate::view::ViewGeometry,
        send: &mut F,
    ) -> Result<bool, TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        if self.config.geom == geom {
            return Ok(false);
        }
        self.config.geom = geom;
        self.send_configure(send)?;
        Ok(true)
    }

    /// The realm-view size this server last told its shim (its spawn
    /// `configure`, or the most recent [`Self::reconfigure`]).
    ///
    /// Test-only, and narrowly so: the *record* is maintained on every
    /// reconfigure the runtime performs, and only this reader has no runtime
    /// caller — nothing in the core needs to ask what it already decided.
    /// It is what lets a test assert that `set_fullscreen` reached the shim
    /// as a real `configure`, rather than that a flag flipped.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn configured_size(&self) -> (u32, u32) {
        self.config.geom.usable()
    }

    /// Dispatch one decoded frame from the shim connection.
    ///
    /// `importer` is the embedder's dmabuf import capability (P1.3.5):
    /// `Some` on a GPU-backed embedder, `None` on headless/CI paths, and
    /// **the same importer for the connection's whole lifetime** — it holds
    /// the retained zero-copy buffer between commits, so swapping or
    /// dropping it mid-connection would orphan that buffer's release.
    ///
    /// Returns `Ok(true)` iff a `commit` was latched (one that waits for its
    /// tree is not, yet: [`commit_in_hand`](Self::commit_in_hand)) — the
    /// embedder should recomposite (redraw) and, once that content has been
    /// presented, call
    /// [`presented`](Self::presented) so the owed `frame_done` goes out.
    /// `Err` means the connection must die: log the fault and close (see
    /// [`ShimFault`] for the two funnels).
    pub fn handle_message<F>(
        &mut self,
        msg: Message,
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<bool, ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        debug_assert!(!self.commit_in_hand(), "a message overtook a held commit");
        let object_id = msg.header.object_id;
        let opcode = msg.header.opcode;
        if object_id == SHIM_SESSION_ID {
            match opcode {
                session::requests::CreateSurface::OPCODE => {
                    let (_, req) = session::requests::CreateSurface::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    // The live-object cap precedes the mint: version 1 has
                    // no destructors, so every surface is a permanent
                    // allocation of core memory (and, via a staged attach,
                    // up to one retained fd) — unbounded minting is the
                    // conventions' fatal resource_exhausted, not a legal
                    // stream.
                    if self.surfaces.len() >= MAX_LIVE_SURFACES {
                        return Err(
                            ShimViolation::ResourceExhausted("live-surface cap exceeded").into(),
                        );
                    }
                    self.allocate_id(req.surface)?;
                    self.surfaces.insert(req.surface, SurfaceState::default());
                    Ok(false)
                }
                session::requests::GetSeat::OPCODE => {
                    let (_, req) = session::requests::GetSeat::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    self.allocate_id(req.seat)?;
                    if self.seat_id.is_some() {
                        return Err(ShimViolation::AlreadyInitialized.into());
                    }
                    self.seat_id = Some(req.seat);
                    Ok(false)
                }
                session::requests::Selection::OPCODE => {
                    // Decoding enforces the IDL's `(max N bytes)` bound before
                    // a byte of this reaches the core's own state: an oversized
                    // `data` is fatal `invalid_argument` here, which is why the
                    // IDL asks the shim to answer `too_large` itself rather than
                    // letting a human's large copy kill their app's shim.
                    let (_, req) = session::requests::Selection::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    self.selection_answer = Some(SelectionAnswer {
                        serial: req.serial,
                        status: req.status,
                        mime: req.mime,
                        data: req.data,
                    });
                    Ok(false)
                }
                session::requests::PointerConstraint::OPCODE => {
                    // Decoding is where the razor's second clause is already
                    // enforced: an out-of-range `kind` or `lifetime` is fatal
                    // `invalid_argument` before a byte of this reaches the
                    // core's own state.
                    let (_, req) = session::requests::PointerConstraint::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    // ...and the razor's FIRST clause, which decoding cannot
                    // reach: a surface id this connection never minted is the
                    // shim violating its own object graph, so it is fatal
                    // `invalid_object` rather than a refusal. Note the
                    // asymmetry with the surface-is-gone case, which is not a
                    // violation at all: version 1 has no destructors, so a
                    // minted surface stays minted and the only way to name one
                    // that is not here is to invent it.
                    if let Some(surface) = req.surface {
                        if !self.surfaces.contains_key(&surface) {
                            return Err(ShimViolation::InvalidObject {
                                object_id: surface,
                                detail: "pointer_constraint names a surface this connection \
                                         never minted",
                            }
                            .into());
                        }
                    }
                    // Parked, never acted on here (field docs). A `kind=none`
                    // withdrawal carries a null surface and an ignored region,
                    // and both travel as they arrived: the table is where the
                    // "the core ignores them in that case rather than treating
                    // a decorated withdrawal as data" rule is applied, because
                    // that is where the state machine is.
                    self.pointer_constraint_ask = Some(crate::input::PointerConstraintAsk {
                        serial: req.serial,
                        surface: req.surface,
                        kind: req.kind,
                        lifetime: req.lifetime,
                        region: crate::input::ConstraintRegion {
                            x: req.x,
                            y: req.y,
                            width: req.width,
                            height: req.height,
                        },
                    });
                    Ok(false)
                }
                session::requests::IdleInhibit::OPCODE => {
                    // Decoding enforces the razor's second clause: an
                    // out-of-range `state` is fatal `invalid_argument` before a
                    // byte of this reaches the core's own state.
                    let (_, req) = session::requests::IdleInhibit::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    // ...and the first clause, which decoding cannot reach: a
                    // surface id this connection never minted is the shim
                    // violating its own object graph. Identical to
                    // `pointer_constraint`'s check, deliberately — two
                    // app-asked requests naming a surface must not disagree
                    // about what naming a surface means.
                    if let Some(surface) = req.surface {
                        if !self.surfaces.contains_key(&surface) {
                            return Err(ShimViolation::InvalidObject {
                                object_id: surface,
                                detail: "idle_inhibit names a surface this connection never \
                                         minted",
                            }
                            .into());
                        }
                    }
                    // Parked, never acted on here (field docs). Whether the
                    // human's screen may blank is a question about the output,
                    // the bound realm and a clock, none of which this type
                    // knows anything about.
                    self.idle_inhibit_ask = Some(crate::backend::blank::IdleInhibitAsk {
                        surface: req.surface,
                        state: req.state,
                    });
                    Ok(false)
                }
                _ => Err(ShimViolation::UnknownOpcode { object_id, opcode }.into()),
            }
        } else if self.surfaces.contains_key(&object_id) {
            match opcode {
                shim_surface::requests::Attach::OPCODE => {
                    self.handle_attach(object_id, msg, send)?;
                    Ok(false)
                }
                shim_surface::requests::Damage::OPCODE => {
                    let (_, req) = shim_surface::requests::Damage::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    self.handle_damage(object_id, req)?;
                    Ok(false)
                }
                shim_surface::requests::Commit::OPCODE => {
                    shim_surface::requests::Commit::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    self.handle_commit(object_id, scene, importer, send)
                }
                shim_surface::requests::PushTree::OPCODE => {
                    let closer = closer_of(&msg);
                    let (_, req) = shim_surface::requests::PushTree::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    let fd = closer.guard(req.fd);
                    self.handle_push_tree(object_id, fd, req.size, req.version)?;
                    Ok(false)
                }
                shim_surface::requests::SetTreeSource::OPCODE => {
                    let (_, req) =
                        shim_surface::requests::SetTreeSource::decode(&msg.bytes, msg.fd)
                            .map_err(ShimViolation::from)?;
                    self.surfaces
                        .get_mut(&object_id)
                        .expect("dispatch routed on a known surface id")
                        .next_tree_source = Some(req.source);
                    Ok(false)
                }
                shim_surface::requests::PushRows::OPCODE => {
                    let closer = closer_of(&msg);
                    let (_, req) = shim_surface::requests::PushRows::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    let fd = closer.guard(req.fd);
                    self.rows
                        .answered(req.serial, || StagedTree::of(fd, req.size))
                        .map_err(ShimViolation::from)?;
                    Ok(false)
                }
                shim_surface::requests::DeclineRows::OPCODE => {
                    let (_, req) = shim_surface::requests::DeclineRows::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    self.rows
                        .declined(req.serial)
                        .map_err(ShimViolation::from)?;
                    Ok(false)
                }
                shim_surface::requests::MarkDescribed::OPCODE => {
                    shim_surface::requests::MarkDescribed::decode(&msg.bytes, msg.fd)
                        .map_err(ShimViolation::from)?;
                    self.surfaces
                        .get_mut(&object_id)
                        .expect("dispatch routed on a known surface id")
                        .pending_described = true;
                    Ok(false)
                }
                _ => Err(ShimViolation::UnknownOpcode { object_id, opcode }.into()),
            }
        } else if self.seat_id == Some(object_id) {
            // vitrin_shim_seat is events-only: it defines no requests, so
            // any opcode toward it is a violation.
            Err(ShimViolation::UnknownOpcode { object_id, opcode }.into())
        } else {
            Err(ShimViolation::InvalidObject {
                object_id,
                detail: "unknown object id",
            }
            .into())
        }
    }

    /// Whether any commit is still owed its `frame_done` — the embedder's
    /// cue to schedule a presentation.
    pub fn wants_presentation(&self) -> bool {
        !self.owed_frame_dones.is_empty()
    }

    /// The committed content has been presented (headless: the composite
    /// completed; nested: the host frame callback fired) at monotonic
    /// `time_ms`. Sends every owed `frame_done` in commit order — exactly
    /// one per commit, so the shim's app paces to the true output cadence.
    pub fn presented<F>(&mut self, time_ms: u32, send: &mut F) -> Result<(), TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        self.tree_unpresented = false;
        if let Some((tree, base)) = self.held_commit.as_mut().and_then(|h| h.waiting.take()) {
            self.tree_reader.start(CommitTree { tree, base });
        }
        while let Some(surface_id) = self.owed_frame_dones.pop_front() {
            let event = shim_surface::events::FrameDone { time_ms };
            send(&event.encode(surface_id))?;
        }
        Ok(())
    }

    /// Whether the shim has minted its seat yet (`get_seat` processed). The
    /// core can only deliver a seat event — and record its delivery-point
    /// audit entry (issue #83) — once it has; a test predicate pumps the loop
    /// until this is true before driving `route_seat`.
    #[cfg(test)]
    pub(crate) fn seat_minted(&self) -> bool {
        self.seat_id.is_some()
    }

    /// Deliver one routed, origin-tagged seat event to the shim (P1.3.7):
    /// the delivery half of the input path, encoding the
    /// [`SeatDelivery`](crate::input::SeatDelivery) toward the session's
    /// seat object. Returns whether it went out: input the core routes to
    /// the realm before the shim has minted its seat "has no destination
    /// and is dropped" (IDL `vitrin_shim_session.get_seat`) — a trace, not
    /// an error. The origin tag rides the wire on every event; this method
    /// only addresses, it never constructs or re-tags (B2).
    pub fn deliver_seat_event<F>(
        &self,
        event: &crate::input::SeatDelivery,
        send: &mut F,
    ) -> Result<bool, TransportError>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let Some(seat_id) = self.seat_id else {
            tracing::trace!("seat event dropped: shim has not minted its seat yet");
            return Ok(false);
        };
        send(&event.encode(seat_id))?;
        Ok(true)
    }

    /// The shim connection is gone (EOF, transport fault, or protocol
    /// violation): drop the realm's surface from the scene so no capture
    /// can ever serve a stale frame, retire any retained zero-copy content
    /// (the importer's texture — and with it the dmabuf-backed buffer — is
    /// dropped; no `released` event exists to send on a dead connection, per
    /// the IDL's "on connection death the core closes every attach fd it
    /// still holds"), reset **this realm's** input-router state so no
    /// implicit-grab or pointer state leaks into the next shim generation (a
    /// stale grab would route off-surface input to an app that never saw the
    /// press — a phantom grab), and release every staged buffer fd (they
    /// close as `self` drops — no fd leak). The embedder calls this exactly
    /// once, with the connection's importer and the session's router, then
    /// forgets server, importer state, and connection. What it still has to do
    /// is give the `request_rows` that waited for this shim their terminals:
    /// they are returned (P2.5.7). Taking the router
    /// here keeps realm teardown a single funnel: an embedder (P1.5.2)
    /// cannot reset the scene but forget the seat state.
    ///
    /// `realm` is why the router reset is [`InputRouter::reset_for`] and not
    /// a bare clear: one router serves a session that may hold several
    /// realms (WS-E.1.2), so a realm dying must forget its **own** seat
    /// state and leave a sibling's alone — otherwise a key the sibling's app
    /// is holding latches down when an unrelated realm exits. The `scene` and
    /// the `importer` handed in are likewise **this realm's own** since
    /// WS-E.1.3 (the embedder resolves both by realm id in
    /// `Presenter::teardown_view`: the scene from `RealmScenes::scene_mut`,
    /// the importer over `RealmGpuContent::slot_mut`), so this drops exactly
    /// the dying realm's surface and exactly its own retained texture, and
    /// leaves every sibling's composed view byte-identical and every
    /// sibling's GPU content resident. They used to be the session's one
    /// scene and one retained slot, where clearing them took whatever
    /// happened to be there -- fail-closed, but not scoped.
    ///
    /// [`InputRouter::reset_for`]: crate::input::InputRouter::reset_for
    pub fn connection_closed<H: crate::input::PreemptionHook>(
        self,
        realm: &crate::grants::RealmId,
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        router: &mut crate::input::InputRouter<H>,
    ) -> Vec<(AskedRows, RowsEnd)> {
        scene.clear_surface();
        if let Some(importer) = importer {
            importer.clear();
        }
        router.reset_for(realm);
        // `self` drops here: every `PendingBuffer.fd` closes with it.
        self.rows.abandon()
    }

    /// Enforce the watermark rule (conventions 3.1) for one `new_id`:
    /// strictly increasing, never reused, inside the client range.
    fn allocate_id(&mut self, id: u32) -> Result<(), ShimViolation> {
        if id <= self.watermark || id > CLIENT_ID_MAX {
            return Err(ShimViolation::InvalidObject {
                object_id: id,
                detail: "new_id at/below the watermark or outside the client range",
            });
        }
        self.watermark = id;
        Ok(())
    }

    /// `push_tree` (P2.1.6): check the envelope and keep the sealed payload's
    /// descriptor as this surface's pending tree. Nothing is read and nothing
    /// reaches the scene until `commit`, so a tree is never served for pixels
    /// that are not yet latched. Legal before the first `attach`: it only
    /// stages, and the commit that would latch it is the request the
    /// `bad_order` razor guards.
    ///
    /// A connection has one pending tree: a push on one surface drops
    /// another's (IDL), so what a shim can leave with the core is one
    /// descriptor, not one per surface.
    fn handle_push_tree(
        &mut self,
        surface_id: u32,
        fd: ReceivedFd,
        size: u32,
        serial: u32,
    ) -> Result<(), ShimViolation> {
        let state = self
            .surfaces
            .get_mut(&surface_id)
            .expect("dispatch routed on a known surface id");
        state
            .pending_tree
            .stage(fd, size, serial)
            .map_err(ShimViolation::InvalidTree)?;
        // The producer named for this push goes with it, and a push with
        // none named has none, whatever an earlier push had (IDL).
        state.staged_tree_source = state.next_tree_source.take();
        for (&other, state) in &mut self.surfaces {
            if other != surface_id {
                state.pending_tree.take();
            }
        }
        tracing::trace!(surface = surface_id, size, serial, "shim push_tree staged");
        Ok(())
    }

    /// `attach`: validate the buffer defensively, then stage it as pending.
    /// A superseded pending buffer is released promptly (`buffer_done
    /// (released)`, unused) — no attach ever leaves ownership dangling.
    fn handle_attach<F>(
        &mut self,
        surface_id: u32,
        msg: Message,
        send: &mut F,
    ) -> Result<(), ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let closer = closer_of(&msg);
        let (_, req) = shim_surface::requests::Attach::decode(&msg.bytes, msg.fd)
            .map_err(ShimViolation::from)?;
        // Before anything below can refuse the buffer: refusing it closes it.
        let fd = closer.guard(req.fd);

        // Geometry validation before anything else — a zero dimension or a
        // stride that cannot hold a row is `invalid_buffer` regardless of
        // kind. 128-bit math: wire-derived u32s can never wrap a check.
        if req.width == 0 || req.height == 0 {
            return Err(ShimViolation::InvalidBuffer(format!(
                "zero dimension: {}x{}",
                req.width, req.height
            ))
            .into());
        }
        let min_stride = u64::from(req.width) * BYTES_PER_PIXEL as u64;
        if u64::from(req.stride) < min_stride {
            return Err(ShimViolation::InvalidBuffer(format!(
                "stride {} below width * 4 = {min_stride}",
                req.stride
            ))
            .into());
        }
        // fd validation, shm only: a dmabuf's fd is the import path's to
        // validate (P1.3.5), and this core never touches a dmabuf fd.
        if req.kind == shim_surface::Kind::Shm {
            // The fd must actually be shmem-backed before *any* other fd
            // syscall trusts it: `F_GET_SEALS` is implemented by the kernel
            // only for memfd/tmpfs/hugetlb files, entirely in-kernel — a
            // FUSE server cannot fake it, and unlike `fstat` it can never
            // block on hostile filesystem I/O. Without this probe a hostile
            // shim could pass a regular file on a mount it controls whose
            // reads stall, wedging the single-threaded core loop at commit
            // (a hang never reaches the DisconnectReason funnel). Shmem
            // reads cannot block on attacker-controlled I/O. No seals are
            // *required* (shim buffers stay unsealed); the fd merely has to
            // be seal-capable.
            if rustix::fs::fcntl_get_seals(&fd).is_err() {
                return Err(ShimViolation::InvalidBuffer(
                    "kind=shm fd is not memfd/shmem-backed (F_GET_SEALS failed)".into(),
                )
                .into());
            }
            // The fd's actual size must cover the declared geometry.
            let required = u128::from(req.stride) * u128::from(req.height);
            let actual = rustix::fs::fstat(&fd)
                .map(|st| st.st_size.max(0) as u128)
                .unwrap_or(0);
            if actual < required {
                return Err(ShimViolation::InvalidBuffer(format!(
                    "fd size {actual} below stride * height = {required}"
                ))
                .into());
            }
        }

        let state = self
            .surfaces
            .get_mut(&surface_id)
            .expect("dispatch routed on a known surface id");

        // Re-attaching a dmabuf cookie whose buffer_done has not returned
        // is `bad_order` (IDL). Two places can be awaiting one: the pending
        // slot (staged, uncommitted) and — under zero-copy (P1.3.5) — the
        // retained slot, whose buffer the GPU is still sampling; the check
        // covers both, regardless of the *new* attach's kind (the cookie
        // names a buffer whose ownership has not returned, which is the
        // whole razor).
        if let Some(pending) = &state.pending_buffer {
            if pending.kind == shim_surface::Kind::Dmabuf && pending.buffer_id == req.buffer_id {
                return Err(ShimViolation::BadOrder(
                    "re-attach of a dmabuf buffer_id still awaiting buffer_done",
                )
                .into());
            }
        }
        if self
            .retained_dmabuf
            .as_ref()
            .is_some_and(|r| r.surface_id == surface_id && r.buffer_id == req.buffer_id)
        {
            return Err(ShimViolation::BadOrder(
                "re-attach of a retained dmabuf buffer_id still awaiting buffer_done",
            )
            .into());
        }

        // Supersede: the replaced pending attach is released promptly,
        // unused (exactly-once buffer_done, in attach order).
        if let Some(old) = state.pending_buffer.take() {
            let event = shim_surface::events::BufferDone {
                buffer_id: old.buffer_id,
                status: shim_surface::BufferStatus::Released,
            };
            send(&event.encode(surface_id))?;
            // `old` (and its fd) drops here.
        }

        state.ever_attached = true;
        state.pending_buffer = Some(PendingBuffer {
            buffer_id: req.buffer_id,
            fd,
            kind: req.kind,
            format: req.format,
            width: req.width,
            height: req.height,
            stride: req.stride,
        });
        Ok(())
    }

    /// `damage`: accumulate one pending rectangle (bounded; see
    /// [`MAX_DAMAGE_RECTS`]). Out-of-bounds or degenerate rectangles are a
    /// non-error — clamping happens at composition, and version 1
    /// recomposites the full view anyway (damage is a verifiable hint, per
    /// the IDL, not a correctness input).
    fn handle_damage(
        &mut self,
        surface_id: u32,
        req: shim_surface::requests::Damage,
    ) -> Result<(), ShimViolation> {
        let state = self
            .surfaces
            .get_mut(&surface_id)
            .expect("dispatch routed on a known surface id");
        if !state.ever_attached {
            return Err(ShimViolation::BadOrder(
                "damage against a never-attached surface",
            ));
        }
        let rect = DamageRect {
            x: req.x,
            y: req.y,
            width: req.width,
            height: req.height,
        };
        if state.pending_damage.len() < MAX_DAMAGE_RECTS {
            state.pending_damage.push(rect);
        } else {
            let last = state
                .pending_damage
                .last_mut()
                .expect("cap is nonzero, so a full Vec has a last element");
            last.union(rect);
        }
        Ok(())
    }

    /// `commit`: latch the pending state, now if it has no tree and once the
    /// tree is read if it has. Returns whether it latched.
    fn handle_commit<F>(
        &mut self,
        surface_id: u32,
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<bool, ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let state = self
            .surfaces
            .get_mut(&surface_id)
            .expect("dispatch routed on a known surface id");
        if !state.ever_attached {
            return Err(ShimViolation::BadOrder("commit against a never-attached surface").into());
        }
        // Before anything latches: the commit past the cap is refused whole,
        // so it costs neither a copy-in nor a queue entry.
        if self.owed_frame_dones.len() >= MAX_OWED_FRAME_DONES {
            return Err(ShimViolation::ResourceExhausted("unanswered-commit cap exceeded").into());
        }
        let Some(tree) = state.pending_tree.take() else {
            self.latch_commit(surface_id, None, scene, importer, send)?;
            return Ok(true);
        };
        // The base cannot go stale while the commit waits: only a latch
        // replaces it, and this is the next one.
        let base = scene.tree_slot().latch_base();
        let waiting = if self.tree_unpresented {
            Some((tree, base))
        } else {
            self.tree_reader.start(CommitTree { tree, base });
            None
        };
        self.held_commit = Some(HeldCommit {
            surface_id,
            waiting,
        });
        // Read in place, it is ready already.
        self.finish_commit(scene, importer, send)
    }

    /// What a thread of this connection's has read: end the asks whose rows it
    /// is, and latch the commit in hand if its tree is ready. Returns whether
    /// one latched.
    pub fn finish_reading<F>(
        &mut self,
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<bool, ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        self.rows
            .finish_reading()
            .map_err(ShimViolation::InvalidTree)?;
        self.finish_commit(scene, importer, send)
    }

    /// Latch the commit in hand if its tree is ready, and say whether it was.
    ///
    /// A payload that breaks a rule of the page is the log-and-close
    /// condition `invalid_tree`, and nothing of its commit latches.
    pub fn finish_commit<F>(
        &mut self,
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<bool, ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let Some(surface_id) = self.held_commit.as_ref().map(|held| held.surface_id) else {
            return Ok(false);
        };
        let Some(outcome) = self.tree_reader.finished() else {
            return Ok(false);
        };
        self.held_commit = None;
        let tree = outcome.map_err(ShimViolation::InvalidTree)?;
        self.latch_commit(surface_id, Some(tree), scene, importer, send)?;
        Ok(true)
    }

    /// Atomically latch pending state, and `tree` with it. The one call site of
    /// [`Scene::commit_with_damage`] on the shim path — copy-in happens
    /// entirely here, before the scene changes, so composition never
    /// observes a partially applied frame — and the one call site of
    /// [`DmabufImporter::import`], so zero-copy content latches at exactly
    /// the same seam.
    fn latch_commit<F>(
        &mut self,
        surface_id: u32,
        tree: Option<Prepared>,
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<(), ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        let state = self
            .surfaces
            .get_mut(&surface_id)
            .expect("dispatch routed on a known surface id");
        // Damage is latched (and logged — per-rectangle wire travel exists
        // so damage-only updates are verifiable in the core log) whether or
        // not a new buffer is pending. An empty `Vec` (no `damage` request
        // this commit — a legal but coarse shim) is what the scene treats as
        // "cannot be bounded", never as "nothing changed".
        let damage_rects = std::mem::take(&mut state.pending_damage);
        let mut described = std::mem::take(&mut state.pending_described);
        tracing::trace!(
            surface = surface_id,
            damage_rects = damage_rects.len(),
            "shim commit"
        );

        match state.pending_buffer.take() {
            // Repaint: no new attach — re-present the current buffer with
            // the new damage. Legal, no buffer_done (no attach to answer).
            // Nothing about the *content* changed (the same buffer is being
            // re-presented), so there is nothing for the scene's damage
            // bookkeeping to accumulate here — only a new attach's copy-in
            // produces content the scene has not already seen.
            None => {}
            Some(pending) => {
                let buffer_id = pending.buffer_id;
                // `None` = disposition deferred: a successful zero-copy
                // import is retained and answers at replacement (the
                // module docs' release semantics); any deferred release it
                // triggered has already been sent, in attach order.
                if let Some(status) =
                    self.apply_buffer(surface_id, pending, &damage_rects, scene, importer, send)?
                {
                    // The mark was about pixels that did not latch. And the
                    // next frame's damage will be against those pixels, so it
                    // will not say all that differs from the ones held here.
                    if status != shim_surface::BufferStatus::Released {
                        described = false;
                        scene.undescribe();
                    }
                    let event = shim_surface::events::BufferDone { buffer_id, status };
                    send(&event.encode(surface_id))?;
                }
            }
        }

        // The tree latches with the same commit (P2.1.6). After the buffer,
        // so a commit that closes the connection on a lying buffer latches
        // nothing of the tree either. A commit with no new push keeps the
        // committed tree (IDL).
        if let Some(tree) = tree {
            let source = self
                .surfaces
                .get_mut(&surface_id)
                .and_then(|state| state.staged_tree_source.take());
            let (nodes, bytes) = tree.size();
            self.tree_unpresented = true;
            self.tree_surface = Some(surface_id);
            match scene.commit_tree(tree) {
                Some(version) => {
                    // Counted once it is latched, so the count is of trees
                    // that reached the served tree, as its entry says.
                    self.tree_sources.add(source, nodes);
                    tracing::trace!(
                        surface = surface_id,
                        bytes,
                        version,
                        "semantic tree latched"
                    )
                }
                None => tracing::error!(
                    surface = surface_id,
                    "this view can number no further trees (its version clock or its node \
                     ids are spent); serving the empty tree rather than reusing one"
                ),
            }
        }

        // After both, because each of them adds to or ends what an earlier
        // commit's mark said (`Scene::drawn_since_described`).
        if described {
            scene.mark_described();
        }

        // Exactly one frame_done owed per commit — even when the buffer
        // failed (the previously committed content is re-presented), so the
        // app's pacing loop never stalls on a rejected buffer (IDL).
        self.owed_frame_dones.push_back(surface_id);
        Ok(())
    }

    /// Consume one pending buffer at commit: copy a valid shm buffer into
    /// the scene, import a valid dmabuf zero-copy, or resolve the
    /// recoverable failure dispositions. Returns the `buffer_done` status —
    /// or `None` when the disposition is deferred (a retained zero-copy
    /// import; see the module docs). The buffer's fd closes on return in
    /// **every** arm — a retaining import consumes it too ("the core takes
    /// ownership of the fd received in attach and closes it before or as
    /// it emits this event"): what a retained import holds is the kernel
    /// buffer via its EGLImage, never an open fd (see
    /// [`crate::dmabuf::GpuContent`]).
    fn apply_buffer<F>(
        &mut self,
        surface_id: u32,
        pending: PendingBuffer,
        damage: &[DamageRect],
        scene: &mut Scene,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<Option<shim_surface::BufferStatus>, ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        if pending.kind == shim_surface::Kind::Dmabuf {
            // The zero-copy path has no separate "upload" step to limit —
            // the GPU samples the client's own buffer directly — so the
            // damage hint has nothing to do here. A successful import (the
            // deferred `None`) is new frame content, latched outside the
            // scene, so it moves the view's epoch here (P2.2.3, D-018(5)); a
            // refused one leaves the previous content, and the epoch, alone.
            let outcome = self.apply_dmabuf(surface_id, pending, importer, send)?;
            if outcome.is_none() {
                self.shown = true;
                scene.bump_epoch(crate::semantic::EpochCause::Frame);
            }
            return Ok(outcome);
        }

        // Renderer limits: recoverable too_large, never a kill (and the
        // sparse-memfd allocation-bomb defense — see the constants).
        let total_bytes =
            u128::from(pending.width) * u128::from(pending.height) * BYTES_PER_PIXEL as u128;
        if pending.width > MAX_SURFACE_DIM
            || pending.height > MAX_SURFACE_DIM
            || total_bytes > MAX_SURFACE_BYTES
        {
            tracing::debug!(
                width = pending.width,
                height = pending.height,
                "buffer exceeds renderer limits: too_large"
            );
            return Ok(Some(shim_surface::BufferStatus::TooLarge));
        }

        // The D3 copy-in: pread rows bounded by the validated geometry —
        // never a mapping — into freshly owned RGBA bytes. A short read
        // means the fd lied since attach (e.g. shrunk: shim buffers are
        // unsealed) — the invalid_buffer log-and-close condition.
        // `handle_attach` proved the fd is memory, so it may close in place.
        let file = File::from(OwnedFd::from(pending.fd));
        let rgba = copy_in(
            &file,
            pending.width,
            pending.height,
            pending.stride,
            pending.format,
        )
        .map_err(|e| ShimViolation::InvalidBuffer(format!("copy-in failed: {e}")))?;
        self.copy_meter.record(rgba.len());
        self.shown = self.shown || !is_black(&rgba);

        // Structurally exact by construction; mapped anyway so a future
        // copy-in bug surfaces as the protocol's own condition, never as a
        // half-applied commit.
        let content = SurfaceContent::from_rgba(rgba, pending.width, pending.height)
            .map_err(|e| ShimViolation::InvalidBuffer(e.to_string()))?;
        // Damage against a retained dmabuf is against pixels the scene never
        // held.
        let damage = if self.retained_dmabuf.is_some() {
            &[]
        } else {
            damage
        };
        scene.commit_with_damage(content, damage);

        // CPU content replaced any retained zero-copy buffer: retire the
        // GPU side (synced — GPU-done is proven, not assumed) and send the
        // deferred release *first*, preserving attach order along the
        // release chain (that buffer was attached before this one).
        if let Some(prev) = self.retained_dmabuf.take() {
            debug_assert!(
                importer.is_some(),
                "a retained dmabuf implies the embedder has an importer (its contract)"
            );
            if let Some(importer) = importer {
                importer.clear();
            }
            let event = shim_surface::events::BufferDone {
                buffer_id: prev.buffer_id,
                status: shim_surface::BufferStatus::Released,
            };
            send(&event.encode(prev.surface_id))?;
        }
        Ok(Some(shim_surface::BufferStatus::Released))
    }

    /// The `kind=dmabuf` arm of [`apply_buffer`](Self::apply_buffer): the
    /// P1.3.5 zero-copy attempt, resolved in the settled order — renderer
    /// dimension limit, import capability, the D3 allowlist (all pure, no
    /// syscall on the fd) — then the importer's own fd probe + import +
    /// probe render, mapping its typed outcome onto the wire dispositions.
    /// This is policy mapping only; every mechanic lives in
    /// [`crate::dmabuf`].
    fn apply_dmabuf<F>(
        &mut self,
        surface_id: u32,
        pending: PendingBuffer,
        importer: Option<&mut dyn DmabufImporter>,
        send: &mut F,
    ) -> Result<Option<shim_surface::BufferStatus>, ShimFault>
    where
        F: FnMut(&[u8]) -> Result<(), TransportError>,
    {
        // GPU max-texture dimension limit: the same recoverable too_large
        // as shm. MAX_SURFACE_BYTES is deliberately *not* applied — it caps
        // the copy-in allocation, and zero-copy allocates nothing
        // core-side.
        if pending.width > MAX_SURFACE_DIM || pending.height > MAX_SURFACE_DIM {
            tracing::debug!(
                width = pending.width,
                height = pending.height,
                "dmabuf exceeds renderer dimension limits: too_large"
            );
            return Ok(Some(shim_surface::BufferStatus::TooLarge));
        }
        // No import capability in this embedder (headless/pixman, CI): the
        // designed fallback — the shim re-attaches the same content as shm.
        // The fd is never touched. Previously committed content stays on
        // screen.
        let Some(importer) = importer else {
            tracing::debug!(
                buffer_id = pending.buffer_id,
                "no dmabuf import capability: directing shim to shm fallback"
            );
            return Ok(Some(shim_surface::BufferStatus::ImportFailed));
        };
        // The D3 allowlist, before any driver call and before any syscall
        // on the fd: xrgb8888/argb8888 with the implied linear modifier,
        // intersected with the renderer's cached import-format table.
        if !importer.supports(pending.format) {
            tracing::debug!(
                buffer_id = pending.buffer_id,
                format = ?pending.format,
                "dmabuf format/modifier outside the renderer's allowlist"
            );
            return Ok(Some(shim_surface::BufferStatus::FormatUnsupported));
        }

        let spec = DmabufSpec {
            format: pending.format,
            width: pending.width,
            height: pending.height,
            stride: pending.stride,
        };
        match importer.import(&spec, pending.fd) {
            // The fd lied (not a dmabuf / size below the geometry): the
            // same invalid_buffer log-and-close razor as the shm arm.
            Err(ImportDenied::FdLie(detail)) => Err(ShimViolation::InvalidBuffer(detail).into()),
            // A genuine import failure — either failure time, collapsed by
            // the importer's probe composite: the recoverable fallback
            // event. Previously committed content stays on screen.
            Err(ImportDenied::Refusal(err)) => {
                tracing::debug!(buffer_id = pending.buffer_id, %err, "directing shim to shm fallback");
                Ok(Some(shim_surface::BufferStatus::ImportFailed))
            }
            Ok(()) => {
                // Zero-copy content latched. The import's synchronous probe
                // drained the GL queue, so the previously retained buffer
                // is provably GPU-done: send its deferred release now
                // (attach order along the release chain), then retain this
                // one — its own buffer_done is deferred to replacement.
                if let Some(prev) = self.retained_dmabuf.take() {
                    let event = shim_surface::events::BufferDone {
                        buffer_id: prev.buffer_id,
                        status: shim_surface::BufferStatus::Released,
                    };
                    send(&event.encode(prev.surface_id))?;
                }
                self.retained_dmabuf = Some(RetainedDmabuf {
                    surface_id,
                    buffer_id: pending.buffer_id,
                });
                Ok(None)
            }
        }
    }
}

/// Whether every pixel of a tightly packed RGBA buffer is black, whatever its
/// alpha. Stops at the first that is not, so a real frame costs a few bytes.
fn is_black(rgba: &[u8]) -> bool {
    rgba.chunks_exact(BYTES_PER_PIXEL)
        .all(|px| px[..3] == [0, 0, 0])
}

/// Copy `height` rows of `width * 4` bytes out of the shim's fd at the
/// declared stride, converting the wire pixel format (little-endian
/// x/argb8888: bytes B,G,R,X|A) to the scene's tightly packed RGBA8888.
/// xrgb8888's padding byte is never trusted (alpha forced opaque);
/// argb8888's alpha is carried through (composition is opaque regardless —
/// the P1.3.3 decision — so this only preserves the client's own bytes).
///
/// # Why the shape of this loop is worth a paragraph
///
/// This is the **hottest loop on the shm path**, and every shm client pays it
/// once per commit. At the 2560x1600 the bare-metal backend's first run drove,
/// that is 4.1 M pixels — and the first cut ran a per-pixel
/// `extend_from_slice(&[b, g, r, a])` into a `Vec` sized only by
/// `with_capacity`, i.e. 4.1 M four-byte appends with a length update apiece.
/// A standalone replica of it measured 2.6 ms per frame compiled `-O` and
/// 104 ms compiled `-O0`.
///
/// The rewrite is byte-for-byte identical by construction — same source
/// bytes, same destination order, same alpha rule — and the existing frame
/// goldens are the net under it. Two changes and nothing clever:
///
/// * the destination is **allocated once at its final size** and written
///   through `chunks_exact_mut`, so the bounds check is per row rather than
///   per pixel and there is no capacity check at all;
/// * the swizzle writes each destination pixel in place instead of appending
///   a temporary four-byte array.
///
/// **This is not the whole of the CPU cost of a frame**, and it is not
/// presented as if it were: the same run also composed every live realm's
/// capture view once per dirty round with no consumer, and was most likely a
/// debug build (see `log_build_identity`). Those are separate questions.
fn copy_in(
    file: &File,
    width: u32,
    height: u32,
    stride: u32,
    format: Format,
) -> io::Result<Vec<u8>> {
    let row_bytes = width as usize * BYTES_PER_PIXEL;
    let mut rgba = vec![0u8; row_bytes * height as usize];
    let mut row = vec![0u8; row_bytes];
    for (y, dst_row) in rgba.chunks_exact_mut(row_bytes.max(1)).enumerate() {
        file.read_exact_at(&mut row, y as u64 * u64::from(stride))?;
        for (src, dst) in row
            .chunks_exact(BYTES_PER_PIXEL)
            .zip(dst_row.chunks_exact_mut(BYTES_PER_PIXEL))
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = match format {
                Format::Xrgb8888 => 0xff,
                Format::Argb8888 => src[3],
            };
        }
    }
    Ok(rgba)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::{AsFd, OwnedFd};

    use rustix::fs::MemfdFlags;
    use vitrin_ipc::Connection;
    use vitrin_mock_shim::{frame_rgba, frame_xrgb8888, MockShim, SurfaceEvent};
    use vitrin_protocol::generated::vitrin_shim_surface::{BufferStatus, Kind};

    use super::*;
    use crate::test_pattern;

    const VIEW_W: u32 = 64;
    const VIEW_H: u32 = 48;
    const SURFACE_ID: u32 = 2;

    /// The geometry these tests run at: an output of `VIEW_W x VIEW_H` with
    /// `--status` off, so the reservation is the trusted band's rows and nothing
    /// else — the geometry of every default session.
    fn geom() -> crate::view::ViewGeometry {
        (VIEW_W, VIEW_H).into()
    }

    /// The realm view one mock frame composes to.
    ///
    /// **The inset, observed end to end** (issue #304): [`MockShim`] renders its
    /// buffers at the size `configure` gave it, which since #304 is the *usable*
    /// view, so a composed frame is the reserved rows as matte followed by the
    /// client's own buffer — flush, with nothing between them and nothing of the
    /// client's overdrawn.
    ///
    /// Written as "matte, then the buffer" rather than by re-deriving a
    /// placement, deliberately: a helper that called `ViewGeometry::place` would
    /// agree with a broken placement by copying it.
    fn composed(frame: u32) -> Vec<u8> {
        let (uw, uh) = geom().usable();
        matte_then(geom(), &frame_rgba(frame, uw, uh))
    }

    /// A `--status`-off geometry whose **usable** view is `w x h`: the output
    /// is that plus the reserved rows. What a test that wants an app of a
    /// given size asks for, now that the app is not told the output's height.
    fn usable_geom(w: u32, h: u32) -> crate::view::ViewGeometry {
        let reserved = crate::consent::TRUST_BAND_HEIGHT;
        crate::view::ViewGeometry::new((w, h + reserved), 0)
    }

    /// The composed view of a client buffer that exactly fills `geom.usable()`:
    /// the reserved rows as matte, then the buffer. Assembled rather than
    /// placed, so it cannot agree with a broken `ViewGeometry::place`.
    fn matte_then(geom: crate::view::ViewGeometry, client: &[u8]) -> Vec<u8> {
        let mut out =
            crate::scene::LETTERBOX_RGBA.repeat((geom.output().0 * geom.reserved_top()) as usize);
        out.extend_from_slice(client);
        out
    }

    /// A fresh server + socketpair: core end, shim end, with `configure`
    /// already sent (the guaranteed-first message).
    fn setup() -> (ShimServer, Scene, Connection, Connection) {
        let (mut core, shim) = Connection::pair().expect("socketpair");
        let server = ShimServer::new(ShimConfig {
            realm: "realm-0".into(),
            geom: (VIEW_W, VIEW_H).into(),
        });
        server
            .send_configure(&mut |frame| core.send_message(frame, None))
            .expect("configure");
        (server, Scene::new(), core, shim)
    }

    /// Receive and dispatch exactly `n` shim messages on the core side,
    /// with no dmabuf import capability (the headless/CI embedder shape).
    /// Returns whether any of them latched a commit.
    fn process_n(
        server: &mut ShimServer,
        scene: &mut Scene,
        core: &mut Connection,
        n: usize,
    ) -> Result<bool, ShimFault> {
        process_n_with(server, scene, core, None, n)
    }

    /// [`process_n`] with an explicit importer — the GPU-embedder shape,
    /// driven in CI through mock importers.
    fn process_n_with(
        server: &mut ShimServer,
        scene: &mut Scene,
        core: &mut Connection,
        mut importer: Option<&mut dyn DmabufImporter>,
        n: usize,
    ) -> Result<bool, ShimFault> {
        let mut committed = false;
        for _ in 0..n {
            let msg = core
                .recv_message()
                .expect("core receive")
                .expect("a message must be waiting");
            // Fresh reborrow per iteration, via `match` — a closure-based
            // `as_deref_mut`/`map` would pin the borrow to the outer
            // lifetime.
            let imp: Option<&mut dyn DmabufImporter> = match &mut importer {
                Some(i) => Some(&mut **i),
                None => None,
            };
            committed |= server
                .handle_message(msg, scene, imp, &mut |frame| core.send_message(frame, None))?;
        }
        Ok(committed)
    }

    /// A memfd holding exactly `bytes`, unsealed (shim buffers carry no
    /// seal contract).
    fn memfd(bytes: &[u8]) -> OwnedFd {
        let fd = rustix::fs::memfd_create("vitrin-shim-test-buffer", MemfdFlags::CLOEXEC)
            .expect("memfd_create");
        let mut file = File::from(fd);
        file.write_all(bytes).expect("write buffer");
        OwnedFd::from(file)
    }

    /// Handcrafted attach with full control over the declared geometry —
    /// the hostile-shim tool the compliant `MockShim` deliberately lacks.
    #[allow(clippy::too_many_arguments)]
    fn send_attach(
        shim: &mut Connection,
        surface_id: u32,
        buffer_id: u32,
        fd: OwnedFd,
        kind: Kind,
        format: Format,
        width: u32,
        height: u32,
        stride: u32,
    ) {
        let attach = shim_surface::requests::Attach {
            buffer_id,
            fd,
            kind,
            format,
            width,
            height,
            stride,
        };
        shim.send_message(&attach.encode(surface_id), Some(attach.fd.as_fd()))
            .expect("send attach");
    }

    fn send_commit(shim: &mut Connection, surface_id: u32) {
        shim.send_message(&shim_surface::requests::Commit {}.encode(surface_id), None)
            .expect("send commit");
    }

    fn send_damage(shim: &mut Connection, surface_id: u32, x: i32, y: i32, w: i32, h: i32) {
        shim.send_message(
            &shim_surface::requests::Damage {
                x,
                y,
                width: w,
                height: h,
            }
            .encode(surface_id),
            None,
        )
        .expect("send damage");
    }

    fn assert_violation(result: Result<bool, ShimFault>, want: &str) {
        match result {
            Err(ShimFault::Violation(v)) => {
                let text = v.to_string();
                assert!(
                    text.contains(want),
                    "expected a `{want}` violation, got: {text}"
                );
            }
            other => panic!("expected a `{want}` violation, got: {other:?}"),
        }
    }

    /// Make a Connection's fd non-blocking so a receive probe can assert
    /// "nothing on the wire" without blocking the test.
    fn set_nonblocking(conn: &Connection) {
        let flags = rustix::fs::fcntl_getfl(conn.as_fd()).unwrap();
        rustix::fs::fcntl_setfl(conn.as_fd(), flags | rustix::fs::OFlags::NONBLOCK).unwrap();
    }

    /// Assert no complete message is waiting on `conn` (which must be
    /// non-blocking).
    fn assert_wire_silent(conn: &mut Connection) {
        match conn.recv_message() {
            Err(TransportError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            other => panic!("expected a silent wire, got: {other:?}"),
        }
    }

    /// **The inset, stated as the property it protects** (issue #304, the unmet
    /// half of issue #215).
    ///
    /// An app is told a view size at `configure` and lays out for exactly it.
    /// This drives that end to end — real socketpair, real `configure`, the mock
    /// shim rendering a buffer at the size it was told, a real commit latched
    /// into the scene — and then runs the human-visible output stage over the
    /// composed view with `--status` **on**. The assertion is the one an inset
    /// exists to make true: **every client pixel that reached the realm view is
    /// still on the human's screen.**
    ///
    /// It is a component test, not milestone evidence: [`MockShim`] is a
    /// unit-test scaffold and no claim here rests on a mock-free gate.
    ///
    /// **It fails without the inset, and that was measured rather than
    /// assumed.** Written first against the pre-change tree — where `configure`
    /// carried the output's full height — it reported `left: 1280, right: 3072`:
    /// of the 64x48 = 3072 client pixels in the realm view, only 64x20 = 1280
    /// survived the output stage, the band's 8 rows and the strip's 20 having
    /// overdrawn exactly `28 * 64 = 1792` of them.
    #[test]
    fn a_configured_app_loses_no_row_to_the_band_or_the_strip() {
        let _fd = crate::capture::tests::fd_lock();

        // A session that asked for a strip, so BOTH halves of the reservation
        // are live: the band's rows, which no session declines, and the
        // strip's, which this one opted into. The server is built at that
        // geometry -- the same one `Presenter::view_geometry` hands the runtime
        // -- so the `configure` the mock reads is the usable view of a
        // `--status` session, not of a default one.
        let mut strip = crate::status::StatusStrip::with_root(
            crate::status::tests::on(),
            std::path::Path::new("/nonexistent/vitrin/power_supply"),
        );
        assert!(strip.refresh(
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(45_296),
            std::time::Instant::now(),
            None,
        ));
        assert_eq!(strip.height(), crate::status::DEFAULT_HEIGHT);
        let with_strip = crate::view::ViewGeometry::new((VIEW_W, VIEW_H), strip.height());

        let (mut core, shim) = Connection::pair().expect("socketpair");
        let mut server = ShimServer::new(ShimConfig {
            realm: "realm-0".into(),
            geom: with_strip,
        });
        server
            .send_configure(&mut |frame| core.send_message(frame, None))
            .expect("configure");
        let mut scene = Scene::new();
        let mut mock = MockShim::start(shim).expect("bring-up");
        assert_eq!((mock.width, mock.height), with_strip.usable());

        // The app renders at exactly the size `configure` gave it.
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        assert!(process_n(&mut server, &mut scene, &mut core, 4).unwrap());
        let view = scene.compose(with_strip);

        let indicator = crate::consent::TrustedIndicator::for_test();
        let output = crate::backend::human_visible_from_view(
            view.clone(),
            &mut crate::consent::ConsentSurface::new(indicator),
            &mut crate::lock::LockSurface::new(indicator),
            &crate::backend::blank::BlankSurface::for_test(),
            &mut strip,
            VIEW_W,
            VIEW_H,
            false,
        );

        // The client's own pixels, counted on both sides of the output stage.
        // The mock's frames are a pure function of (frame, x, y) and share no
        // value with the matte, the band or the strip's greys, so this counts
        // client content and nothing else.
        let (uw, uh) = with_strip.usable();
        let client = frame_rgba(0, uw, uh);
        let distinct: std::collections::BTreeSet<[u8; 4]> = client
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect();
        let count = |buf: &[u8]| -> usize {
            buf.chunks_exact(4)
                .filter(|p| distinct.contains(&[p[0], p[1], p[2], p[3]]))
                .count()
        };
        let in_view = count(&view);
        assert!(
            in_view > 0,
            "the realm view must carry client pixels at all"
        );
        assert_eq!(
            count(&output),
            in_view,
            "the band and the strip overdrew client rows: the app was configured \
             at the output's full height instead of the usable view"
        );

        // ...and the strip really did draw, so the equality above is not the
        // equality of two frames with no chrome on either.
        assert_ne!(
            view, output,
            "the output stage must have changed the frame, or nothing was drawn to overdraw with"
        );
    }

    #[test]
    fn configure_is_the_first_message_with_the_assigned_identity() {
        let _fd = crate::capture::tests::fd_lock();
        let (_server, _scene, _core, shim) = setup();
        let mut shim = shim;
        let msg = shim.recv_message().unwrap().unwrap();
        let (object_id, configure) =
            session::events::Configure::decode(&msg.bytes, msg.fd).unwrap();
        assert_eq!(object_id, SHIM_SESSION_ID);
        assert_eq!(configure.realm, "realm-0");
        // **The USABLE view, not the output** (issue #304): the shim is told
        // what its app actually has, which is the output minus the rows the
        // core reserves — here the trusted band's, `--status` being off.
        assert_eq!(
            (configure.width, configure.height),
            geom().usable(),
            "configure must carry the usable view, or the app lays out for rows it never sees"
        );
        assert_ne!(
            (configure.width, configure.height),
            (VIEW_W, VIEW_H),
            "...and the usable view is really smaller than the output, or the assertion above \
             would hold with no inset at all"
        );
    }

    #[test]
    fn frame_loop_commits_into_the_scene_and_answers_buffer_then_frame_done() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        assert_eq!(
            (mock.width, mock.height),
            geom().usable(),
            "the app renders at the size `configure` gave it: the usable view"
        );

        // create_surface, then one full frame: attach + damage + commit.
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        let committed = process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        assert!(committed, "commit must ask the embedder to redraw");

        // Atomic latch: the scene now composes exactly frame 0.
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(0));

        // buffer_done(released) is prompt (the copy is done) and precedes
        // the presentation-paced frame_done.
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 1,
                status: BufferStatus::Released,
            }
        );
        assert!(server.wants_presentation());
        server
            .presented(42, &mut |frame| core.send_message(frame, None))
            .unwrap();
        assert!(!server.wants_presentation());
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::FrameDone { time_ms: 42 }
        );
    }

    #[test]
    fn pending_state_is_invisible_until_commit() {
        // The no-tearing acceptance, at the seam where it is decided: a
        // commit racing a redraw can never yield a torn mix because
        // *nothing* between attach and commit changes what compose
        // returns. Every intermediate compose equals frame N or frame N+1
        // exactly — and each mock frame differs in every pixel, so a mix
        // would equal neither.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");

        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        let frame0 = composed(0);
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), frame0);

        // Stage frame 1 (attach + damage) without committing: a redraw at
        // any interleaving point still composes frame 0, byte for byte.
        mock.attach_frame(1).unwrap();
        process_n(&mut server, &mut scene, &mut core, 1).unwrap(); // attach only
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            frame0,
            "attach staged, not applied"
        );
        process_n(&mut server, &mut scene, &mut core, 1).unwrap(); // damage
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            frame0,
            "damage staged, not applied"
        );

        // The commit latches wholesale: the very next compose is frame 1
        // exactly — never a mix.
        mock.commit().unwrap();
        let committed = process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        assert!(committed);
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(1));
    }

    #[test]
    fn frame_done_paces_to_the_presentation_cadence() {
        // The pacing acceptance in miniature, with the presentation clock
        // under test control: the compliant shim renders frame N+1 only
        // after frame N's frame_done, so with T presentation ticks it
        // completes exactly T frames — it can never run ahead of the
        // cadence, and no frame_done exists before its tick.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        process_n(&mut server, &mut scene, &mut core, 1).unwrap(); // create_surface
        set_nonblocking(mock_conn(&mut mock));

        const TICKS: u32 = 4;
        for n in 0..TICKS {
            mock.attach_frame(n).unwrap();
            mock.commit().unwrap();
            process_n(&mut server, &mut scene, &mut core, 3).unwrap();
            // buffer_done is prompt...
            assert_eq!(
                mock.next_surface_event().unwrap(),
                SurfaceEvent::BufferDone {
                    buffer_id: n + 1,
                    status: BufferStatus::Released,
                }
            );
            // ...but no frame_done exists before the presentation tick:
            // the shim is blocked, unable to render ahead of the cadence.
            assert_wire_silent(mock_conn(&mut mock));
            assert!(server.wants_presentation());

            // Tick: present, and the owed frame_done is released.
            server
                .presented(n * 16, &mut |frame| core.send_message(frame, None))
                .unwrap();
            assert_eq!(
                mock.next_surface_event().unwrap(),
                SurfaceEvent::FrameDone { time_ms: n * 16 }
            );
            assert_eq!(
                scene.compose((VIEW_W, VIEW_H).into()),
                composed(n),
                "tick {n} presents exactly frame {n}"
            );
        }
    }

    /// Reach the mock shim's transport connection for wire probes. (The
    /// fixture keeps it private by design; tests that must probe the raw
    /// wire go through this accessor helper.)
    fn mock_conn(mock: &mut MockShim) -> &mut Connection {
        mock.connection_mut()
    }

    #[test]
    fn commits_between_presentations_each_get_a_frame_done_in_order() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");

        // Two full frames committed before any presentation: both owed.
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        mock.attach_frame(1).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 7).unwrap();

        // Both buffer_dones, in attach order.
        for id in [1, 2] {
            assert_eq!(
                mock.next_surface_event().unwrap(),
                SurfaceEvent::BufferDone {
                    buffer_id: id,
                    status: BufferStatus::Released,
                }
            );
        }
        // One presentation flushes both owed frame_dones (one per commit).
        server
            .presented(7, &mut |frame| core.send_message(frame, None))
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                mock.next_surface_event().unwrap(),
                SurfaceEvent::FrameDone { time_ms: 7 }
            );
        }
        assert!(!server.wants_presentation());
        // The scene holds the last commit.
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(1));
    }

    #[test]
    fn repaint_commit_without_new_attach_is_legal() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        mock.next_surface_event().unwrap(); // buffer_done
        server
            .presented(1, &mut |frame| core.send_message(frame, None))
            .unwrap();
        mock.next_surface_event().unwrap(); // frame_done of the first commit

        // Damage + commit with no new attach: a repaint. No buffer_done
        // (there is no attach to answer), one owed frame_done, content
        // unchanged.
        send_damage(mock_conn(&mut mock), SURFACE_ID, 0, 0, 8, 8);
        send_commit(mock_conn(&mut mock), SURFACE_ID);
        let committed = process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(committed);
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(0));
        server
            .presented(9, &mut |frame| core.send_message(frame, None))
            .unwrap();
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::FrameDone { time_ms: 9 }
        );
    }

    #[test]
    fn superseded_attach_is_released_promptly_and_unused() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");

        // Attach frame 0 (cookie 1), then supersede with frame 1 (cookie
        // 2) before any commit.
        mock.attach_frame(0).unwrap();
        mock.attach_frame(1).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 6).unwrap();

        // The superseded attach's ownership returns first (attach order),
        // released without ever being used; the commit then uses cookie 2.
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 1,
                status: BufferStatus::Released,
            }
        );
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 2,
                status: BufferStatus::Released,
            }
        );
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(1));
    }

    #[test]
    fn buffer_size_change_mid_stream_is_legal_and_letterboxed() {
        // The settled mid-stream-resize decision (module docs): each attach
        // carries its own geometry; commit replaces the size wholesale and
        // the scene letterboxes the mismatch at 1:1.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        {
            let msg = shim.recv_message().unwrap().unwrap(); // configure
            drop(msg);
        }
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();

        // First commit at the view size, second at half size.
        let full = frame_xrgb8888(0, VIEW_W, VIEW_H);
        send_attach(
            &mut shim,
            SURFACE_ID,
            1,
            memfd(&full),
            Kind::Shm,
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        );
        send_commit(&mut shim, SURFACE_ID);
        let (sw, sh) = (VIEW_W / 2, VIEW_H / 2);
        let small = frame_xrgb8888(1, sw, sh);
        send_attach(
            &mut shim,
            SURFACE_ID,
            2,
            memfd(&small),
            Kind::Shm,
            Format::Xrgb8888,
            sw,
            sh,
            sw * 4,
        );
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 5).unwrap();

        // The composed view letterboxes the smaller buffer, centered 1:1
        // (the P1.3.3 matte), client bytes unresampled — inside the USABLE
        // rectangle since issue #304, so the vertical centring is of the rows
        // below the reservation and the horizontal centring is unchanged.
        let out = scene.compose(geom());
        let expected_small = frame_rgba(1, sw, sh);
        let (uw, uh) = geom().usable();
        let (ox, oy) = (
            ((uw - sw) / 2) as usize,
            (geom().reserved_top() + (uh - sh) / 2) as usize,
        );
        for y in 0..sh as usize {
            let dst = ((oy + y) * VIEW_W as usize + ox) * BYTES_PER_PIXEL;
            let src = y * sw as usize * BYTES_PER_PIXEL;
            assert_eq!(
                out[dst..dst + sw as usize * BYTES_PER_PIXEL],
                expected_small[src..src + sw as usize * BYTES_PER_PIXEL],
                "resized client row {y} must appear unscaled"
            );
        }
        assert_eq!(
            out[..4],
            crate::scene::LETTERBOX_RGBA,
            "matte at the corner after the resize"
        );
    }

    #[test]
    fn damage_before_any_attach_is_bad_order() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        send_damage(&mut shim, SURFACE_ID, 0, 0, 1, 1);
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 2),
            "bad_order",
        );
    }

    #[test]
    fn commit_before_any_attach_is_bad_order() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        send_commit(&mut shim, SURFACE_ID);
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 2),
            "bad_order",
        );
    }

    #[test]
    fn invalid_geometry_is_invalid_buffer() {
        let _fd = crate::capture::tests::fd_lock();
        for (w, h, stride, bytes) in [
            // Zero dimensions.
            (0u32, 4u32, 16u32, 64usize),
            (4, 0, 16, 64),
            // Stride below width * 4.
            (4, 4, 15, 64),
            // fd smaller than stride * height.
            (4, 4, 16, 63),
        ] {
            let (mut server, mut scene, mut core, mut shim) = setup();
            shim.recv_message().unwrap().unwrap(); // configure
            shim.send_message(
                &session::requests::CreateSurface {
                    surface: SURFACE_ID,
                }
                .encode(SHIM_SESSION_ID),
                None,
            )
            .unwrap();
            send_attach(
                &mut shim,
                SURFACE_ID,
                1,
                memfd(&vec![0u8; bytes]),
                Kind::Shm,
                Format::Xrgb8888,
                w,
                h,
                stride,
            );
            assert_violation(
                process_n(&mut server, &mut scene, &mut core, 2),
                "invalid_buffer",
            );
        }
    }

    #[test]
    fn huge_geometry_cannot_wrap_the_size_check() {
        // u32::MAX x u32::MAX at stride u32::MAX: stride * height overflows
        // 64-bit math; the 128-bit check must reject it against any real fd
        // size rather than wrapping to a small number.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        send_attach(
            &mut shim,
            SURFACE_ID,
            1,
            memfd(&[0u8; 64]),
            Kind::Shm,
            Format::Xrgb8888,
            u32::MAX,
            u32::MAX,
            u32::MAX,
        );
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 2),
            "invalid_buffer",
        );
    }

    #[test]
    fn sparse_giant_buffer_is_recoverable_too_large() {
        // A sparse memfd can honestly *have* a giant size (ftruncate
        // allocates nothing), so the fd-size check passes — the renderer
        // limit then takes the recoverable buffer_done(too_large) path
        // instead of allocating gigabytes inside the TCB. Previously
        // committed content survives.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        mock.next_surface_event().unwrap(); // buffer_done frame 0

        // 32768 x 32768 x 4 = 4 GiB declared, honest sparse size.
        let (gw, gh) = (MAX_SURFACE_DIM * 2, MAX_SURFACE_DIM * 2);
        let fd = rustix::fs::memfd_create("vitrin-shim-test-sparse", MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, u64::from(gw) * 4 * u64::from(gh)).unwrap();
        send_attach(
            mock_conn(&mut mock),
            SURFACE_ID,
            99,
            fd,
            Kind::Shm,
            Format::Xrgb8888,
            gw,
            gh,
            gw * 4,
        );
        send_commit(mock_conn(&mut mock), SURFACE_ID);
        let committed = process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(committed, "a failed-buffer commit still presents");

        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 99,
                status: BufferStatus::TooLarge,
            }
        );
        // Previous content stays; the pacing loop is not stalled.
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(0));
        server
            .presented(3, &mut |frame| core.send_message(frame, None))
            .unwrap();
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::FrameDone { time_ms: 3 }
        );
    }

    #[test]
    fn shrunk_memfd_after_attach_fails_commit_as_invalid_buffer() {
        // Shim buffers are unsealed, so the fd can lie *after* the attach
        // validation. The pread copy-in turns that into a clean
        // invalid_buffer kill — never a SIGBUS in the TCB (which is why
        // commit never maps the fd).
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        let pixels = frame_xrgb8888(0, VIEW_W, VIEW_H);
        let fd = memfd(&pixels);
        let shrink_handle = fd.try_clone().unwrap();
        send_attach(
            &mut shim,
            SURFACE_ID,
            1,
            fd,
            Kind::Shm,
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        );
        // Attach validates fine against the honest size...
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        // ...then the shim shrinks the file out from under the core.
        rustix::fs::ftruncate(&shrink_handle, 16).unwrap();
        send_commit(&mut shim, SURFACE_ID);
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 1),
            "invalid_buffer",
        );
        // The scene never saw a partial frame.
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            test_pattern::render(VIEW_W, VIEW_H)
        );
    }

    #[test]
    fn dmabuf_commit_directs_shm_fallback_and_still_paces() {
        // The no-importer embedder (headless/pixman — the CI path): a
        // dmabuf commit resolves as the IDL's recoverable fallback
        // (buffer_done(import_failed)) with the fd never touched, previous
        // content survives, and the commit still earns its frame_done —
        // flow g-prime of the prose page.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        mock.next_surface_event().unwrap(); // buffer_done frame 0

        // "dmabuf" attach (any fd: the core must not touch it) + commit.
        send_attach(
            mock_conn(&mut mock),
            SURFACE_ID,
            50,
            memfd(&[0u8; 4]),
            Kind::Dmabuf,
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        );
        send_commit(mock_conn(&mut mock), SURFACE_ID);
        let committed = process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(committed);

        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 50,
                status: BufferStatus::ImportFailed,
            }
        );
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            composed(0),
            "previously committed content remains on screen"
        );
        server
            .presented(5, &mut |frame| core.send_message(frame, None))
            .unwrap();
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::FrameDone { time_ms: 5 },
            "a rejected buffer must not stall the pacing loop"
        );

        // The shm fallback then lands normally.
        mock.attach_frame(1).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 3).unwrap();
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(1));
    }

    #[test]
    fn dmabuf_reattach_before_buffer_done_is_bad_order() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        send_attach(
            &mut shim,
            SURFACE_ID,
            7,
            memfd(&[0u8; 4]),
            Kind::Dmabuf,
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        );
        send_attach(
            &mut shim,
            SURFACE_ID,
            7,
            memfd(&[0u8; 4]),
            Kind::Dmabuf,
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        );
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 3),
            "bad_order",
        );
    }

    /// A scriptable [`DmabufImporter`] — the CI stand-in for the GLES
    /// importer, letting every policy mapping in `apply_dmabuf` be driven
    /// without a GPU. It also counts calls, so tests can prove ordering
    /// claims ("the allowlist is checked *before* any import").
    struct MockImporter {
        supported: Vec<Format>,
        /// Scripted outcomes for successive `import` calls.
        outcomes: std::collections::VecDeque<Result<(), ImportDenied>>,
        import_calls: usize,
        /// Mirrors the renderer-side retained-content slot.
        holds_content: bool,
        clears: usize,
    }

    impl MockImporter {
        fn new(
            supported: &[Format],
            outcomes: impl IntoIterator<Item = Result<(), ImportDenied>>,
        ) -> Self {
            Self {
                supported: supported.to_vec(),
                outcomes: outcomes.into_iter().collect(),
                import_calls: 0,
                holds_content: false,
                clears: 0,
            }
        }
    }

    impl DmabufImporter for MockImporter {
        fn supports(&self, format: Format) -> bool {
            self.supported.contains(&format)
        }

        fn import(&mut self, _spec: &DmabufSpec, _fd: ReceivedFd) -> Result<(), ImportDenied> {
            self.import_calls += 1;
            let outcome = self
                .outcomes
                .pop_front()
                .expect("import called more often than the test scripted");
            if outcome.is_ok() {
                self.holds_content = true;
            }
            outcome
        }

        fn clear(&mut self) {
            self.clears += 1;
            self.holds_content = false;
        }
    }

    fn refusal() -> ImportDenied {
        ImportDenied::Refusal(crate::dmabuf::ImportError {
            stage: crate::dmabuf::ImportStage::FirstRender,
            detail: "scripted failure".into(),
        })
    }

    #[test]
    fn dmabuf_allowlist_miss_is_format_unsupported_before_any_import() {
        // The D3 allowlist is enforced before any driver call: a format the
        // renderer's table does not carry resolves as the recoverable
        // format_unsupported event with the importer's import path — and
        // therefore the fd — never touched. The connection survives and
        // the shm path keeps working.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        let mut importer = MockImporter::new(&[Format::Xrgb8888], []);
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 1).unwrap();

        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Argb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();

        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 1,
                status: BufferStatus::FormatUnsupported,
            }
        );
        assert_eq!(
            importer.import_calls, 0,
            "an allowlist miss must never reach the import path"
        );
        server
            .presented(1, &mut |frame| core.send_message(frame, None))
            .unwrap();
        mock.next_surface_event().unwrap(); // frame_done

        // The directed shm fallback lands normally afterwards.
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(0));
    }

    #[test]
    fn dmabuf_import_refusal_falls_back_to_shm_end_to_end() {
        // The R3 acceptance in CI: an import failure (here scripted at the
        // first-render stage — the same mapping covers EGL-time rejection)
        // produces the explicit fallback event, previously committed
        // content stays on screen, pacing continues, and the surface then
        // keeps updating via shm.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        let mut importer =
            MockImporter::new(&[Format::Xrgb8888, Format::Argb8888], [Err(refusal())]);

        // Frame 0 over shm first, so "previous content" is real content.
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 4).unwrap();
        mock.next_surface_event().unwrap(); // buffer_done frame 0
        server
            .presented(1, &mut |frame| core.send_message(frame, None))
            .unwrap();
        mock.next_surface_event().unwrap(); // frame_done

        // The failing dmabuf commit: explicit fallback event, no kill.
        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        let committed =
            process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert!(committed, "a failed-buffer commit still presents");
        assert_eq!(importer.import_calls, 1);
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 2,
                status: BufferStatus::ImportFailed,
            }
        );
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            composed(0),
            "previously committed content remains on screen"
        );
        server
            .presented(2, &mut |frame| core.send_message(frame, None))
            .unwrap();
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::FrameDone { time_ms: 2 },
            "a rejected buffer must not stall the pacing loop"
        );

        // The surface keeps updating via shm afterwards (the acceptance's
        // second half), and the copy meter shows the copy-in regime.
        mock.attach_frame(1).unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(1));
        assert_eq!(
            server.copy_meter().copies(),
            2,
            "exactly the two shm commits copied pixels; the dmabuf commit copied none"
        );
    }

    #[test]
    fn dmabuf_fd_lie_reported_by_the_importer_is_invalid_buffer() {
        // The importer's fd probe found a lie (not a dmabuf / size below
        // the geometry): the same invalid_buffer log-and-close razor as the
        // shm arm — connection-fatal, no fallback event.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        let mut importer = MockImporter::new(
            &[Format::Xrgb8888],
            [Err(ImportDenied::FdLie("scripted fd lie".into()))],
        );
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 1).unwrap();
        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        assert_violation(
            process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3),
            "invalid_buffer",
        );
    }

    #[test]
    fn successful_dmabuf_import_defers_release_until_replacement() {
        // The zero-copy release semantics (module docs), end to end over
        // the wire: a successfully imported buffer earns no buffer_done at
        // its own commit — the GPU keeps sampling it — and is released
        // exactly when the next successful commit replaces it; a shm
        // commit retires the retained buffer (importer.clear, synced)
        // before its own prompt release, preserving attach order along the
        // release chain. The CPU scene is never touched by zero-copy
        // content.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        let mut importer = MockImporter::new(&[Format::Xrgb8888], [Ok(()), Ok(())]);
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 1).unwrap();
        set_nonblocking(mock_conn(&mut mock));

        // Commit A (cookie 1): imported, retained, unanswered.
        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert!(importer.holds_content);
        // Its pixels are never read, so an imported buffer counts as it is.
        assert!(server.has_shown_something());
        assert_wire_silent(mock_conn(&mut mock)); // no buffer_done: deferred
        server
            .presented(1, &mut |frame| core.send_message(frame, None))
            .unwrap();
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::FrameDone { time_ms: 1 },
            "pacing is independent of the deferred buffer disposition"
        );
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            test_pattern::render(VIEW_W, VIEW_H),
            "zero-copy content never enters the CPU scene"
        );

        // Commit B (cookie 2): replaces A — A's released arrives now.
        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 1,
                status: BufferStatus::Released,
            },
            "the replaced buffer is released exactly at replacement"
        );
        assert_wire_silent(mock_conn(&mut mock)); // B itself: deferred
        server
            .presented(2, &mut |frame| core.send_message(frame, None))
            .unwrap();
        mock.next_surface_event().unwrap(); // frame_done

        // Commit C over shm (cookie 3): retires B (clear + sync) and
        // releases it BEFORE C's own prompt release — attach order.
        mock.attach_frame(5).unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert_eq!(importer.clears, 1, "shm content must retire the GPU side");
        assert!(!importer.holds_content);
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 2,
                status: BufferStatus::Released,
            },
            "the retained buffer's release precedes the shm buffer's (attach order)"
        );
        assert_eq!(
            mock.next_surface_event().unwrap(),
            SurfaceEvent::BufferDone {
                buffer_id: 3,
                status: BufferStatus::Released,
            }
        );
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(5));
        assert_eq!(
            server.copy_meter().copies(),
            1,
            "only the shm commit copied client pixels"
        );
    }

    #[test]
    fn reattach_of_retained_dmabuf_cookie_is_bad_order() {
        // The deferred-release consequence the IDL already legislates: the
        // retained cookie's ownership has not returned, so re-attaching it
        // — with either kind — is the bad_order log-and-close.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        let mut importer = MockImporter::new(&[Format::Xrgb8888], [Ok(())]);
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 1).unwrap();

        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();

        // Cookie 1 is retained; a hostile re-attach names it again.
        send_attach(
            mock_conn(&mut mock),
            SURFACE_ID,
            1,
            memfd(&[0u8; 4]),
            Kind::Dmabuf,
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        );
        assert_violation(
            process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 1),
            "bad_order",
        );
    }

    #[test]
    fn teardown_with_retained_dmabuf_clears_the_importer() {
        // Shim death while a zero-copy buffer is retained: no released
        // event exists to send (the wire is gone), but the importer must
        // drop its texture — and with it the dmabuf fd — on the same
        // teardown path that clears the scene.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        let mut importer = MockImporter::new(&[Format::Xrgb8888], [Ok(())]);
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 1).unwrap();
        mock.attach_dmabuf(
            memfd(&[0u8; 4]),
            Format::Xrgb8888,
            VIEW_W,
            VIEW_H,
            VIEW_W * 4,
        )
        .unwrap();
        mock.commit().unwrap();
        process_n_with(&mut server, &mut scene, &mut core, Some(&mut importer), 3).unwrap();
        assert!(importer.holds_content);

        let mut router = crate::input::InputRouter::detached(crate::input::NoopHook);
        server.connection_closed(
            &crate::grants::RealmId::new("realm-0"),
            &mut scene,
            Some(&mut importer),
            &mut router,
        );
        assert_eq!(importer.clears, 1);
        assert!(
            !importer.holds_content,
            "teardown must drop the GPU content"
        );
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            test_pattern::render(VIEW_W, VIEW_H)
        );
    }

    #[test]
    fn second_get_seat_is_already_initialized() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        for seat in [2u32, 3u32] {
            shim.send_message(
                &session::requests::GetSeat { seat }.encode(SHIM_SESSION_ID),
                None,
            )
            .unwrap();
        }
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 2),
            "already_initialized",
        );
    }

    #[test]
    fn watermark_violations_are_invalid_object() {
        let _fd = crate::capture::tests::fd_lock();
        // Reuse of the bootstrap id, a non-increasing id, and the reserved
        // server range each kill the connection.
        for bad_id in [SHIM_SESSION_ID, 0u32, 0xff00_0000u32] {
            let (mut server, mut scene, mut core, mut shim) = setup();
            shim.recv_message().unwrap().unwrap(); // configure
            shim.send_message(
                &session::requests::CreateSurface { surface: bad_id }.encode(SHIM_SESSION_ID),
                None,
            )
            .unwrap();
            assert_violation(
                process_n(&mut server, &mut scene, &mut core, 1),
                "invalid_object",
            );
        }
        // Non-increasing relative to an earlier mint.
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        for id in [5u32, 3u32] {
            shim.send_message(
                &session::requests::CreateSurface { surface: id }.encode(SHIM_SESSION_ID),
                None,
            )
            .unwrap();
        }
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 2),
            "invalid_object",
        );
    }

    #[test]
    fn surface_flood_is_resource_exhausted() {
        // The conventions' per-connection live-object cap: version 1 has no
        // destructors, so a shim streaming create_surface pins core memory
        // (and potentially one staged fd) per surface forever. The mint
        // past the cap is the fatal resource_exhausted confinement — the
        // core's state stays O(1), not O(messages).
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        for i in 0..=MAX_LIVE_SURFACES as u32 {
            shim.send_message(
                &session::requests::CreateSurface { surface: 2 + i }.encode(SHIM_SESSION_ID),
                None,
            )
            .unwrap();
        }
        // The first MAX_LIVE_SURFACES mints are legal...
        process_n(&mut server, &mut scene, &mut core, MAX_LIVE_SURFACES).unwrap();
        assert_eq!(server.surfaces.len(), MAX_LIVE_SURFACES);
        // ...the one past the cap kills the connection.
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 1),
            "resource_exhausted",
        );
    }

    /// GHSA-m327-vrg8-qjjc: with no output frame completing, a shim that
    /// commits without waiting for `frame_done` must hit a bound, not grow
    /// the queue. Up to the bound every commit is legal and is answered.
    #[test]
    fn a_commit_flood_without_presentation_is_resource_exhausted() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        let surface = 2u32;
        shim.send_message(
            &session::requests::CreateSurface { surface }.encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        // The cap is on commits, not on buffers, so skip the attach.
        server.surfaces.get_mut(&surface).unwrap().ever_attached = true;
        let commit = shim_surface::requests::Commit {}.encode(surface);

        for round in 0..2 {
            for _ in 0..MAX_OWED_FRAME_DONES {
                shim.send_message(&commit, None).unwrap();
            }
            process_n(&mut server, &mut scene, &mut core, MAX_OWED_FRAME_DONES).unwrap();
            assert_eq!(server.owed_frame_dones.len(), MAX_OWED_FRAME_DONES);
            if round == 0 {
                // A presentation pays the debt and the shim may go on.
                let mut answered = 0;
                server
                    .presented(7, &mut |_| {
                        answered += 1;
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(answered, MAX_OWED_FRAME_DONES);
            }
        }

        shim.send_message(&commit, None).unwrap();
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 1),
            "resource_exhausted",
        );
        assert_eq!(server.owed_frame_dones.len(), MAX_OWED_FRAME_DONES);
    }

    #[test]
    fn non_shmem_shm_fd_is_rejected_at_attach() {
        // A kind=shm fd that is not memfd/shmem-backed must die at attach,
        // before any other syscall trusts it: reads (or even fstat) on a
        // hostile fd — e.g. a file on a shim-controlled FUSE mount — can
        // block, wedging the single-threaded core loop with no funnel able
        // to fire. /dev/null stands in as a deterministic non-shmem fd
        // (F_GET_SEALS fails on it as it does on any non-shmem file).
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        let hostile = OwnedFd::from(File::open("/dev/null").unwrap());
        send_attach(
            &mut shim,
            SURFACE_ID,
            1,
            hostile,
            Kind::Shm,
            Format::Xrgb8888,
            1,
            1,
            4,
        );
        // The distinctive probe message, not the fd-size check: the seals
        // probe must be what rejects the fd (it runs first, because fstat
        // itself is unsafe on a hostile fd).
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 2),
            "not memfd/shmem-backed",
        );
    }

    /// GHSA-324v-j43p-g446: every way this server gives up a shim's fd, on an
    /// fd whose close sleeps for a minute. The refusals themselves are right,
    /// and refusing an fd closes it.
    #[test]
    fn an_fd_that_is_slow_to_close_never_holds_the_core() {
        let _fd = crate::capture::tests::fd_lock();
        #[derive(Debug, Clone, Copy)]
        enum Drops {
            ShmNotMemory,
            BadGeometry,
            DmabufWithoutImporter,
            Superseded,
            UnsealedTree,
            Teardown,
        }
        for case in [
            Drops::ShmNotMemory,
            Drops::BadGeometry,
            Drops::DmabufWithoutImporter,
            Drops::Superseded,
            Drops::UnsealedTree,
            Drops::Teardown,
        ] {
            let (mut server, mut scene, mut core, mut shim) = setup();
            shim.recv_message().unwrap().unwrap(); // configure
            let create = session::requests::CreateSurface {
                surface: SURFACE_ID,
            };
            shim.send_message(&create.encode(SHIM_SESSION_ID), None)
                .unwrap();
            process_n(&mut server, &mut scene, &mut core, 1).unwrap();

            // `_far` keeps the fd slow until the case is over.
            let (fd, _far) = vitrin_mock_shim::lingering_socket(60).unwrap();
            if let Drops::UnsealedTree = case {
                let push = shim_surface::requests::PushTree {
                    fd,
                    size: 0,
                    version: 1,
                    format: vitrin_protocol::generated::vitrin_view::TreeFormat::CanonicalV1,
                };
                shim.send_message(&push.encode(SURFACE_ID), Some(push.fd.as_fd()))
                    .unwrap();
            } else {
                let (kind, width) = match case {
                    Drops::ShmNotMemory => (Kind::Shm, 1),
                    Drops::BadGeometry => (Kind::Dmabuf, 0),
                    _ => (Kind::Dmabuf, 1),
                };
                let format = Format::Xrgb8888;
                send_attach(&mut shim, SURFACE_ID, 1, fd, kind, format, width, 1, 4);
            }

            let started = std::time::Instant::now();
            let outcome = process_n(&mut server, &mut scene, &mut core, 1);
            match case {
                Drops::ShmNotMemory => assert_violation(outcome, "not memfd/shmem-backed"),
                Drops::BadGeometry => assert_violation(outcome, "zero dimension"),
                Drops::UnsealedTree => assert_violation(outcome, "invalid_tree"),
                Drops::DmabufWithoutImporter => {
                    outcome.unwrap();
                    send_commit(&mut shim, SURFACE_ID);
                    process_n(&mut server, &mut scene, &mut core, 1).unwrap();
                }
                Drops::Superseded => {
                    outcome.unwrap();
                    let next = memfd(&[0; 4]);
                    let format = Format::Xrgb8888;
                    send_attach(&mut shim, SURFACE_ID, 2, next, Kind::Shm, format, 1, 1, 4);
                    process_n(&mut server, &mut scene, &mut core, 1).unwrap();
                }
                Drops::Teardown => {
                    outcome.unwrap();
                    drop(server);
                }
            }
            drop(core);
            let took = started.elapsed();
            assert!(
                took < std::time::Duration::from_secs(20),
                "{case:?} waited {took:?} in close(2)"
            );
        }
    }

    fn send_tree(shim: &mut Connection, surface_id: u32, version: u32, bytes: &[u8]) {
        let push = shim_surface::requests::PushTree {
            fd: vitrin_mock_shim::sealed_memfd_with_bytes(bytes).unwrap(),
            size: bytes.len() as u32,
            version,
            format: vitrin_protocol::generated::vitrin_view::TreeFormat::CanonicalV1,
        };
        shim.send_message(&push.encode(surface_id), Some(push.fd.as_fd()))
            .unwrap();
    }

    /// [`setup`] with one surface per id of `surfaces`, each with a buffer
    /// attached and nothing committed.
    fn setup_attached(surfaces: &[u32]) -> (ShimServer, Scene, Connection, Connection) {
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        for &surface in surfaces {
            shim.send_message(
                &session::requests::CreateSurface { surface }.encode(SHIM_SESSION_ID),
                None,
            )
            .unwrap();
            let format = Format::Xrgb8888;
            send_attach(
                &mut shim,
                surface,
                1,
                memfd(&[0; 4]),
                Kind::Shm,
                format,
                1,
                1,
                4,
            );
        }
        process_n(&mut server, &mut scene, &mut core, 2 * surfaces.len()).unwrap();
        (server, scene, core, shim)
    }

    /// Poll the commit in hand until it latches or is refused.
    fn finish(
        server: &mut ShimServer,
        scene: &mut Scene,
        core: &mut Connection,
    ) -> Result<(), ShimFault> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !server.finish_commit(scene, None, &mut |frame| core.send_message(frame, None))? {
            assert!(std::time::Instant::now() < deadline, "the tree never came");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(())
    }

    /// GHSA-xw4h-mw8h-qx9r: a commit with a tree latches when the tree has
    /// been read, whole, and at most one does per presented frame.
    #[test]
    fn a_commit_waits_for_its_tree_and_the_next_tree_for_a_presentation() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup_attached(&[SURFACE_ID]);
        // No loop here: the wakes go nowhere and the test polls instead.
        let (idle, _peer) = Connection::pair().unwrap();
        let (_source, outbox) = vitrin_ipc::ConnectionSource::with_outbox(idle).unwrap();
        server.read_on_threads(outbox.waker());

        send_tree(
            &mut shim,
            SURFACE_ID,
            1,
            &vitrin_mock_shim::button_tree("one"),
        );
        send_commit(&mut shim, SURFACE_ID);
        let latched = process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(!latched, "a commit with a tree waits for it");
        assert!(server.commit_in_hand());
        assert_eq!(scene.surface_size(), None, "no pixels ahead of their tree");
        assert!(!server.wants_presentation());
        finish(&mut server, &mut scene, &mut core).unwrap();
        assert!(!server.commit_in_hand());
        assert_eq!(scene.surface_size(), Some((1, 1)));
        let first = scene.tree().version;
        assert_ne!(first, 0, "the tree latched with them");
        assert!(server.wants_presentation());

        // The first tree has not been presented: the second is not even read.
        send_tree(
            &mut shim,
            SURFACE_ID,
            2,
            &vitrin_mock_shim::button_tree("two"),
        );
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut send = |frame: &[u8]| core.send_message(frame, None);
        assert!(!server.finish_commit(&mut scene, None, &mut send).unwrap());
        assert!(server.held_commit.as_ref().unwrap().waiting.is_some());
        assert_eq!(scene.tree().version, first);
        server.presented(1, &mut send).unwrap();
        finish(&mut server, &mut scene, &mut core).unwrap();
        assert!(scene.tree().version > first);
    }

    /// GHSA-mfwp-6fhv-hw52: pixels and a tree are each taken for one the other
    /// does not match until a commit carries `mark_described`. After it, what
    /// the next commits say they drew is what does not match, and nothing does
    /// once a commit does not say, or moves a node, or has its buffer refused.
    #[test]
    fn only_a_marked_commit_leaves_the_surface_described() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup_attached(&[SURFACE_ID]);
        let mark = |shim: &mut Connection| {
            let mark = shim_surface::requests::MarkDescribed {};
            shim.send_message(&mark.encode(SURFACE_ID), None).unwrap();
        };
        let attach = |shim: &mut Connection, id: u32| {
            let format = vitrin_protocol::generated::vitrin_view::Format::Xrgb8888;
            send_attach(
                shim,
                SURFACE_ID,
                id,
                memfd(&[0; 4]),
                Kind::Shm,
                format,
                1,
                1,
                4,
            );
        };
        let whole = |scene: &Scene| scene.drawn_since_described() == Some(&[]);
        let nothing = |scene: &Scene| scene.drawn_since_described().is_none();
        let tree = vitrin_mock_shim::button_tree("one");
        // The same button one pixel to the right: its `x` is the word at 32.
        let mut moved = tree.clone();
        moved[32] += 1;

        // Pixels and a tree, unmarked.
        send_tree(&mut shim, SURFACE_ID, 1, &tree);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(nothing(&scene));

        // The mark waits for its commit, and that commit changes nothing else.
        let (epoch, generation) = (scene.epoch(), scene.generation());
        mark(&mut shim);
        process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        assert!(nothing(&scene), "pending until the commit");
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        assert!(whole(&scene));
        assert_eq!((scene.epoch(), scene.generation()), (epoch, generation));

        // A repaint of the same content does not end it; new pixels do.
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        assert!(whole(&scene));
        attach(&mut shim, 7);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(nothing(&scene), "the frame did not say what it drew");

        // Marked with the pixels themselves, then ended by a tree alone, if it
        // moves the button and not if it is the same again.
        attach(&mut shim, 8);
        mark(&mut shim);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 3).unwrap();
        assert!(whole(&scene));
        // A commit waits with its tree until the last one was presented.
        server.presented(1, &mut |_| Ok(())).unwrap();
        send_tree(&mut shim, SURFACE_ID, 2, &tree);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(whole(&scene), "every node is where it was");
        server.presented(2, &mut |_| Ok(())).unwrap();
        send_tree(&mut shim, SURFACE_ID, 3, &moved);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(nothing(&scene), "the tree is newer than the pixels");

        // A frame that says what it drew adds that, commit after commit.
        mark(&mut shim);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        for id in [9, 10] {
            attach(&mut shim, id);
            send_damage(&mut shim, SURFACE_ID, 0, 0, 0, 0);
            if id == 10 {
                send_damage(&mut shim, SURFACE_ID, 0, 0, 1, 1);
            }
            send_commit(&mut shim, SURFACE_ID);
            let n = if id == 10 { 4 } else { 3 };
            process_n(&mut server, &mut scene, &mut core, n).unwrap();
            let drawn = scene.drawn_since_described().map(<[_]>::len);
            assert_eq!(
                drawn,
                Some(id as usize - 9),
                "a zero rectangle drew nothing"
            );
        }

        // A mark for a buffer the core could not use describes nothing.
        mark(&mut shim);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert!(whole(&scene));
        let too_wide = MAX_SURFACE_DIM + 1;
        send_attach(
            &mut shim,
            SURFACE_ID,
            11,
            memfd(&vec![0; too_wide as usize * 4]),
            Kind::Shm,
            vitrin_protocol::generated::vitrin_view::Format::Xrgb8888,
            too_wide,
            1,
            too_wide * 4,
        );
        send_damage(&mut shim, SURFACE_ID, 0, 0, 1, 1);
        mark(&mut shim);
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        assert!(nothing(&scene));
    }

    /// A tree the reader refuses takes its whole commit with it.
    #[test]
    fn a_commit_whose_tree_is_malformed_latches_nothing() {
        let _fd = crate::capture::tests::fd_lock();
        for on_a_thread in [false, true] {
            let (mut server, mut scene, mut core, mut shim) = setup_attached(&[SURFACE_ID]);
            let (idle, _peer) = Connection::pair().unwrap();
            let (_source, outbox) = vitrin_ipc::ConnectionSource::with_outbox(idle).unwrap();
            if on_a_thread {
                server.read_on_threads(outbox.waker());
            }
            let good = vitrin_mock_shim::button_tree("ok");
            send_tree(&mut shim, SURFACE_ID, 1, &good[..good.len() - 1]);
            process_n(&mut server, &mut scene, &mut core, 1).expect("its header is sound");
            send_commit(&mut shim, SURFACE_ID);
            let outcome = process_n(&mut server, &mut scene, &mut core, 1)
                .and_then(|_| finish(&mut server, &mut scene, &mut core).map(|()| true));
            assert_violation(outcome, "invalid_tree");
            assert_eq!(scene.surface_size(), None);
            assert_eq!(scene.tree().version, 0);
        }
    }

    /// One pending tree per connection: what a shim can leave with the core
    /// does not grow with its surfaces.
    #[test]
    fn a_tree_pushed_on_one_surface_discards_the_one_pending_on_another() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup_attached(&[2, 3]);
        let tree = vitrin_mock_shim::button_tree("ok");
        send_tree(&mut shim, 2, 1, &tree);
        send_tree(&mut shim, 3, 1, &tree);
        send_commit(&mut shim, 2);
        process_n(&mut server, &mut scene, &mut core, 3).unwrap();
        assert_eq!(scene.tree().version, 0, "surface 2 has no tree to latch");
        send_commit(&mut shim, 3);
        process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        assert_ne!(scene.tree().version, 0, "surface 3 still has its own");
    }

    #[test]
    fn unknown_object_and_unknown_opcode_are_fatal() {
        let _fd = crate::capture::tests::fd_lock();
        // A request toward an id nobody minted.
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        send_commit(&mut shim, 1234);
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 1),
            "invalid_object",
        );

        // An opcode the session does not define.
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        let mut frame = session::requests::GetSeat { seat: 2 }.encode(SHIM_SESSION_ID);
        frame[6] = 9; // opcode byte of the 8-byte header
        shim.send_message(&frame, None).unwrap();
        assert_violation(
            process_n(&mut server, &mut scene, &mut core, 1),
            "unknown opcode",
        );
    }

    #[test]
    fn damage_flood_stays_bounded() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        mock.attach_frame(0).unwrap();
        process_n(&mut server, &mut scene, &mut core, 3).unwrap();

        // A shim streaming damage forever without committing must pin O(1)
        // memory, not O(messages): rectangles past the cap fold into a
        // bounding box.
        for i in 0..(MAX_DAMAGE_RECTS as i32 * 4) {
            send_damage(mock_conn(&mut mock), SURFACE_ID, i, i, 1, 1);
            process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        }
        let state = server.surfaces.get(&SURFACE_ID).unwrap();
        assert_eq!(state.pending_damage.len(), MAX_DAMAGE_RECTS);
    }

    /// The shim's own first frame is a black one it draws before its app has a
    /// window, so a realm has shown something only once a pixel is not black.
    #[test]
    fn a_black_frame_is_not_something_shown() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        process_n(&mut server, &mut scene, &mut core, 1).unwrap();
        let mut commit = |buffer_id: u32, pixels: &[u8]| {
            send_attach(
                &mut shim,
                SURFACE_ID,
                buffer_id,
                memfd(pixels),
                Kind::Shm,
                Format::Xrgb8888,
                2,
                2,
                8,
            );
            send_commit(&mut shim, SURFACE_ID);
            assert!(process_n(&mut server, &mut scene, &mut core, 2).unwrap());
            server.has_shown_something()
        };

        // Opaque black, as the shim draws it, is not the absence of bytes.
        let black = [0, 0, 0, 0xff].repeat(4);
        let mut one_pixel = black.clone();
        one_pixel[13] = 1;
        assert!(!commit(1, &black));
        assert!(commit(2, &one_pixel));
        // A latch: an app that goes dark has still been seen.
        assert!(commit(3, &black));
    }

    #[test]
    fn argb_buffers_copy_in_with_client_bytes_intact() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        // One argb8888 pixel with non-opaque alpha: wire bytes B,G,R,A.
        send_attach(
            &mut shim,
            SURFACE_ID,
            1,
            memfd(&[0x30, 0x20, 0x10, 0x00]),
            Kind::Shm,
            Format::Argb8888,
            1,
            1,
            4,
        );
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 3).unwrap();
        // Composition is opaque (P1.3.3): the client's color bytes appear
        // exactly, alpha forced 0xFF at compose. Composed at a geometry whose
        // usable view is the one pixel the client committed, so the pixel has
        // a row of its own below the reservation (issue #304).
        let geom = usable_geom(1, 1);
        assert_eq!(
            scene.compose(geom),
            matte_then(geom, &[0x10, 0x20, 0x30, 0xff])
        );
    }

    #[test]
    fn stride_padded_rows_copy_only_the_validated_bounds() {
        // stride > width * 4: the copy must read exactly width * 4 bytes
        // per row at the declared stride, never the padding.
        let _fd = crate::capture::tests::fd_lock();
        let (mut server, mut scene, mut core, mut shim) = setup();
        shim.recv_message().unwrap().unwrap(); // configure
        shim.send_message(
            &session::requests::CreateSurface {
                surface: SURFACE_ID,
            }
            .encode(SHIM_SESSION_ID),
            None,
        )
        .unwrap();
        let (w, h, stride) = (2u32, 2u32, 16u32); // 8 payload + 8 padding per row
        let rgba = frame_rgba(4, w, h);
        let tight = vitrin_mock_shim::rgba_to_xrgb8888(&rgba);
        let mut padded = Vec::new();
        for row in tight.chunks_exact(w as usize * 4) {
            padded.extend_from_slice(row);
            padded.extend_from_slice(&[0xde; 8]); // padding the core must ignore
        }
        send_attach(
            &mut shim,
            SURFACE_ID,
            1,
            memfd(&padded),
            Kind::Shm,
            Format::Xrgb8888,
            w,
            h,
            stride,
        );
        send_commit(&mut shim, SURFACE_ID);
        process_n(&mut server, &mut scene, &mut core, 3).unwrap();
        let geom = usable_geom(w, h);
        assert_eq!(scene.compose(geom), matte_then(geom, &rgba));
    }

    #[test]
    fn connection_teardown_clears_the_scene_and_leaks_no_fd() {
        // Process-isolated, not merely `fd_lock`-serialized: the measured
        // quantity is the process-global open-fd count, which a
        // *non-measuring* test on the harness pool perturbs whether or not
        // it holds the lock (`capture::tests::run_fd_isolated`'s docs, the
        // #74/#80 race). This test used to read `/proc/self/fd` directly,
        // which is exactly the pattern `open_fd_count`'s debug_assert
        // exists to forbid -- and reading it directly is how it evaded
        // that guard. It went red the moment an unrelated test was added
        // and the thread schedule shifted.
        crate::capture::tests::run_fd_isolated(
            "shim::tests::connection_teardown_clears_the_scene_and_leaks_no_fd",
            connection_teardown_clears_the_scene_and_leaks_no_fd_body,
        );
    }

    fn connection_teardown_clears_the_scene_and_leaks_no_fd_body() {
        let baseline = crate::capture::tests::open_fd_count();
        let (mut server, mut scene, mut core, shim) = setup();
        let mut mock = MockShim::start(shim).expect("bring-up");
        mock.attach_frame(0).unwrap();
        mock.commit().unwrap();
        process_n(&mut server, &mut scene, &mut core, 4).unwrap();
        // Stage a pending attach the server still holds the fd of.
        mock.attach_frame(1).unwrap();
        process_n(&mut server, &mut scene, &mut core, 2).unwrap();
        assert_eq!(scene.compose((VIEW_W, VIEW_H).into()), composed(0));

        // Stage an implicit grab in the realm's router (emulated is the
        // origin a test outside `crate::input` can mint; grab mechanics
        // are origin-blind) so the teardown funnel's reset is observable.
        use crate::input::{InputRouter, NoopHook, SeatInput, SeatInputKind};
        use vitrin_protocol::generated::vitrin_actuator_pointer::ButtonState;
        let realm = crate::grants::RealmId::new("realm-0");
        let mut router = InputRouter::detached(NoopHook);
        // The router's seat state is per realm and per shim generation, so
        // every route below names the realm, exactly as `session::route_seat`
        // does -- or the scoped reset has nothing of this realm's to forget.
        let view: crate::view::ViewGeometry = (VIEW_W, VIEW_H).into();
        let surface = Some(view.usable());
        let button = |state| SeatInputKind::Button {
            button: 0x110,
            state,
        };
        assert!(router
            .route_emulated(
                &realm,
                SeatInput::emulated(SeatInputKind::Motion {
                    x: 1.0,
                    // A view coordinate inside the app: its first row is the
                    // one after the reservation (issue #304).
                    y: 1.0 + f64::from(view.reserved_top()),
                }),
                view,
                surface,
            )
            .is_some());
        assert!(router
            .route_emulated(
                &realm,
                SeatInput::emulated(button(ButtonState::Pressed)),
                view,
                surface
            )
            .is_some());

        // Shim death: the embedder tears the server down — one funnel for
        // all realm state (scene, buffer fds, and this realm's seat/router
        // state).
        server.connection_closed(&realm, &mut scene, None, &mut router);
        // No grab survived the generation: the stale release is unpaired
        // at the next shim's seat and dropped.
        assert!(router
            .route_emulated(
                &realm,
                SeatInput::emulated(button(ButtonState::Released)),
                view,
                surface
            )
            .is_none());
        drop(mock);
        drop(core);
        // Never a stale frame: the scene falls back to the background.
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()),
            test_pattern::render(VIEW_W, VIEW_H)
        );
        // Every held buffer fd (including the staged pending one) closed.
        assert_eq!(
            crate::capture::tests::open_fd_count(),
            baseline,
            "no fd may leak on shim teardown"
        );
    }

    /// Cross-track conformance: the **real C shim** (E6, P1.6.2) driven by
    /// the **real core**, over a socketpair the real spawn manager placed.
    ///
    /// Everything else in this module tests the core against
    /// `vitrin-mock-shim` -- a compliant peer written by the same hand, in
    /// the same language, from the same understanding of the spec. That is
    /// exactly the shape of test that agrees with itself: if both sides
    /// misread the IDL identically, it passes. This test is the one that
    /// cannot, because the peer is a separately built C program that
    /// consumes only the generated wire header and the prose.
    ///
    /// It is opt-in: `shim/` is outside the Cargo workspace (Meson, C), so
    /// `cargo test` cannot build the binary and must not fail for its
    /// absence. Point `VITRIN_C_SHIM_BIN` at it to run the check:
    ///
    /// ```text
    /// meson setup shim/build shim && meson compile -C shim/build
    /// VITRIN_C_SHIM_BIN=$PWD/shim/build/vitrin-shim cargo test -p vitrin-core c_shim
    /// ```
    ///
    /// Opt-in, but NOT silently so under CI. A test that skips itself
    /// reports green while proving nothing, and that is not a hypothetical
    /// here: this check shipped wired to no job at all, passing on every
    /// run without ever spawning a shim. So CI must say which it means --
    /// point `VITRIN_C_SHIM_BIN` at a built shim (the `conformance` job) or
    /// declare the skip with `VITRIN_C_SHIM_CONFORMANCE_SKIP` (the `rust`
    /// job, which has no C toolchain). A job that does neither fails here,
    /// which is the only way an unwired cross-track check cannot masquerade
    /// as a passing one.
    ///
    /// Whether a C shim was built and pointed at by `VITRIN_C_SHIM_BIN`.
    ///
    /// A [`vitrin_skip::Verdict`], not an `Option<OsString>`, and that is
    /// the whole point (#288): a guard that hands back the path is a guard
    /// whose answer the test has observed, and observing it is what lets a
    /// future edit wrap the body in `if let Some(..)` and skip in silence.
    /// The path is re-read by [`c_shim_bin`] after the guard instead.
    pub(crate) fn c_shim_built() -> vitrin_skip::Verdict {
        vitrin_skip::Verdict::capable_if(
            std::env::var_os("VITRIN_C_SHIM_BIN").is_some(),
            "VITRIN_C_SHIM_BIN is unset, so the C shim was never built and this cross-track \
             check proved nothing. Build the shim and point the variable at it (see the \
             `conformance` job in .github/workflows/ci.yml), or set \
             VITRIN_C_SHIM_CONFORMANCE_SKIP=1 in a job that cannot build C.",
        )
    }

    /// The built C shim [`c_shim_built`] just vouched for.
    ///
    /// Panics rather than skips if it is gone: between the guard and here
    /// nothing may quietly stop being true.
    pub(crate) fn c_shim_bin() -> std::path::PathBuf {
        let bin = std::path::PathBuf::from(
            std::env::var_os("VITRIN_C_SHIM_BIN").expect("the guard above said it is set"),
        );
        assert!(
            bin.is_file(),
            "VITRIN_C_SHIM_BIN does not name a file: {}",
            bin.display()
        );
        bin
    }

    /// What passing proves, none of which the C-side harness can establish
    /// on its own: the C shim's frames survive THIS server's validation --
    /// the `F_GET_SEALS` shmem probe, the 128-bit geometry-versus-fd-size
    /// arithmetic, the watermark rule on its two minted ids, the
    /// `bad_order` razor, and the copy-in that actually reads its memfd.
    #[test]
    fn c_shim_conforms_to_the_real_core() {
        // The `assert!` this replaced was the one skip in the repository that
        // already had the right idea -- an UNDECLARED skip under CI was red --
        // and `vitrin_skip::C_SHIM` is that idea generalised
        // (`Require::UnderCiUnlessDeclared`), so the behaviour is unchanged.
        // What is new is the marker line: the DECLARED skip used to print
        // through `eprintln!`, which `cargo test` captures for a passing
        // test, so the `rust` job's log said `ok` and named nothing (#288).
        vitrin_skip::skip_unless!(vitrin_skip::C_SHIM, c_shim_built());
        let shim_bin = c_shim_bin();

        let _fd = crate::capture::tests::fd_lock();
        let base = crate::spawn::tests::scratch();
        // The C shim is the core-inserted `--shim` binary under test (issue
        // #103), the realm's fd-3 peer -- so it is the shim *program*, not the
        // app. Since #104 the shim actually forks/execs the app command the
        // core conveys after `--`, so the app can no longer be the shim itself
        // (a second vitrin-shim, execed with no fd 3, would refuse to start and
        // its immediate exit would race the shim's commit down via SIGCHLD).
        // The app is instead a trivial `sleep`: it never connects to the shim's
        // Wayland socket, so the shim still composites and commits its EMPTY
        // realm view -- the frame this test validates -- while the app stays
        // alive until teardown reaps it. The duration is a few minutes, not a
        // day: it comfortably outlives DEADLINE (10s) so the app is always live
        // during the test, but if the watchdog below has to SIGKILL a wedged
        // shim -- bypassing its reap -- the orphaned `sleep` clears in minutes
        // rather than lingering for 24h on a developer's machine.
        let paths = crate::spawn::SpawnPaths::under(&base, &shim_bin);
        let app_bin = ["/usr/bin/sleep", "/bin/sleep"]
            .iter()
            .map(std::path::PathBuf::from)
            .find(|p| p.is_file())
            .expect("the conformance app needs a `sleep` at /usr/bin or /bin");
        let (mut recorder, _log) = crate::recorder::tests::scratch_recorder("c-shim-conformance");

        // The shim must run headless on the software renderer: this test is
        // the CI path, and CI has no GPU. Those names are passed through the
        // spawn manager's own allowlist rather than set on the child
        // directly, because the allowlist is the only route a realm's app
        // environment is allowed to grow by.
        let env_allow: Vec<String> = [
            "WLR_BACKENDS",
            "WLR_RENDERER",
            "WLR_RENDERER_ALLOW_SOFTWARE",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let realm = crate::realm::tests::realm_with_spawn(
            "realm-0",
            &app_bin,
            &["300".to_string()],
            &env_allow,
        );
        let mut spawned = crate::spawn::spawn_realm_with_env(
            &realm,
            &paths,
            &mut recorder,
            crate::spawn::SpawnOrigin::Startup,
            |name| match name {
                "WLR_BACKENDS" => Some("headless".into()),
                "WLR_RENDERER" => Some("pixman".into()),
                "WLR_RENDERER_ALLOW_SOFTWARE" => Some("1".into()),
                _ => None,
            },
        )
        .expect("the C shim must spawn");

        let mut server = ShimServer::new(ShimConfig {
            realm: "realm-0".into(),
            geom: (VIEW_W, VIEW_H).into(),
        });
        let mut scene = Scene::new();
        server
            .send_configure(&mut |frame| spawned.connection_mut().send_message(frame, None))
            .expect("configure is the core's first message");

        // A watchdog, because the receive below is blocking: a shim that
        // says nothing must fail this test as a closed connection, not hang
        // the suite forever. Killing it produces EOF, which the loop reports.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watchdog = {
            let done = std::sync::Arc::clone(&done);
            let pid = spawned.pid();
            std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + crate::spawn::tests::DEADLINE;
                while std::time::Instant::now() < deadline {
                    if done.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                }
            })
        };

        // Drive the server until the shim's first commit latches. With no
        // app connected the shim still composites its (empty) realm view,
        // which is the frame under test: what matters here is that the
        // wire, the fd and the geometry are the ones this server accepts.
        let mut committed = false;
        let mut saw_surface_mint = false;
        while !committed {
            let Some(msg) = spawned
                .connection_mut()
                .recv_message()
                .expect("the C shim's framing must be readable")
            else {
                panic!("the C shim closed the connection before committing");
            };
            if msg.header.object_id == SHIM_SESSION_ID
                && msg.header.opcode == session::requests::CreateSurface::OPCODE
            {
                saw_surface_mint = true;
            }
            // The real dispatch, with the real validation. A violation --
            // a stride lie, a non-shmem fd, an id at or below the watermark,
            // a commit before any attach -- surfaces here as a ShimFault,
            // which is precisely the failure this test exists to catch.
            let conn = spawned.connection_mut();
            committed = server
                .handle_message(msg, &mut scene, None, &mut |frame| {
                    conn.send_message(frame, None)
                })
                .expect("the C shim must not violate the shim protocol");
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        watchdog.join().expect("watchdog thread");
        assert!(saw_surface_mint, "the shim must mint its surface");

        // The commit really reached the scene: the realm view now has the
        // shim's composed content at the geometry the core configured.
        assert_eq!(
            scene.compose((VIEW_W, VIEW_H).into()).len(),
            VIEW_W as usize * VIEW_H as usize * BYTES_PER_PIXEL,
            "the committed frame must compose at the configured realm-view size"
        );
        assert!(
            server.wants_presentation(),
            "a commit owes exactly one frame_done"
        );
        server
            .presented(1234, &mut |frame| {
                spawned.connection_mut().send_message(frame, None)
            })
            .expect("frame_done goes out");

        // Orderly teardown: SIGTERM the shim rather than SIGKILL it, so it runs
        // its own teardown and reaps the `sleep` app it forked (#104) -- a
        // SIGKILL would leave that app orphaned for its full duration. This
        // also exercises, from the real core's side, that killing the shim
        // takes its app down with it (P1.5.2).
        if let Some(pid) = rustix::process::Pid::from_raw(spawned.pid() as i32) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        let _ = spawned.child_mut().wait();
        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- pointer constraints (WS-E.4.2, issue #222) ------------------------

    fn send_pointer_constraint(
        shim: &mut Connection,
        serial: u32,
        surface: Option<u32>,
        kind: session::PointerConstraintKind,
    ) {
        let req = session::requests::PointerConstraint {
            serial,
            surface,
            kind,
            lifetime: session::PointerConstraintLifetime::Persistent,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        shim.send_message(&req.encode(SHIM_SESSION_ID), None)
            .expect("send pointer_constraint");
    }

    /// **A `pointer_constraint` is parked, never acted on** — the discipline
    /// this type keeps for every cross-cutting effect.
    ///
    /// The server knows about one connection's object graph and nothing about
    /// the realm registry or the router's constraint table, so all it may do is
    /// decode, check the object graph, and hand the ask to the runtime.
    #[test]
    fn a_pointer_constraint_ask_is_parked_for_the_runtime_to_drain() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        let create = session::requests::CreateSurface {
            surface: SURFACE_ID,
        };
        shim.send_message(&create.encode(SHIM_SESSION_ID), None)
            .expect("create_surface");
        send_pointer_constraint(
            &mut shim,
            42,
            Some(SURFACE_ID),
            session::PointerConstraintKind::Lock,
        );
        process_n(&mut server, &mut scene, &mut core, 2).expect("both are legal");

        let ask = server
            .take_pointer_constraint_ask()
            .expect("the ask is parked for the runtime");
        assert_eq!(ask.serial, 42);
        assert_eq!(ask.surface, Some(SURFACE_ID));
        assert_eq!(ask.kind, session::PointerConstraintKind::Lock);
        assert!(
            server.take_pointer_constraint_ask().is_none(),
            "the drain empties the slot: an ask is acted on exactly once"
        );
    }

    /// **A second ask before the drain replaces the first** — the same answer
    /// the constraint table itself gives a second ask, so the two halves cannot
    /// disagree about which one won.
    #[test]
    fn a_second_ask_before_the_drain_replaces_the_first() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        let create = session::requests::CreateSurface {
            surface: SURFACE_ID,
        };
        shim.send_message(&create.encode(SHIM_SESSION_ID), None)
            .expect("create_surface");
        send_pointer_constraint(
            &mut shim,
            1,
            Some(SURFACE_ID),
            session::PointerConstraintKind::Lock,
        );
        send_pointer_constraint(
            &mut shim,
            2,
            Some(SURFACE_ID),
            session::PointerConstraintKind::Confine,
        );
        process_n(&mut server, &mut scene, &mut core, 3).expect("all three are legal");
        let ask = server.take_pointer_constraint_ask().expect("one ask");
        assert_eq!(ask.serial, 2);
    }

    /// **A constraint naming a surface this connection never minted is fatal
    /// `invalid_object`** — the error razor's first clause, which decoding
    /// cannot reach.
    ///
    /// Version 1 has no destructors, so a minted surface stays minted: the only
    /// way to name one that is not here is to invent it, which is the shim
    /// violating its own object graph rather than asking for something the
    /// deployment declines.
    #[test]
    fn a_pointer_constraint_over_an_unminted_surface_is_fatal() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        send_pointer_constraint(
            &mut shim,
            1,
            Some(4242),
            session::PointerConstraintKind::Lock,
        );
        let err = process_n(&mut server, &mut scene, &mut core, 1)
            .expect_err("a surface this connection never minted is a violation");
        assert!(
            matches!(
                err,
                ShimFault::Violation(ShimViolation::InvalidObject {
                    object_id: 4242,
                    ..
                })
            ),
            "expected invalid_object, got {err}"
        );
        assert!(
            server.take_pointer_constraint_ask().is_none(),
            "a violating ask must not reach the constraint table"
        );
    }

    fn send_idle_inhibit(
        shim: &mut Connection,
        surface: Option<u32>,
        state: session::IdleInhibitState,
    ) {
        let req = session::requests::IdleInhibit { surface, state };
        shim.send_message(&req.encode(SHIM_SESSION_ID), None)
            .expect("send idle_inhibit");
    }

    /// **An `idle_inhibit` is parked, never acted on** (D-042, issue #306) —
    /// the same discipline as its two siblings, and the reason is if anything
    /// clearer here: whether the human's screen may blank depends on the output,
    /// the bound realm and a clock, and this type knows about none of the three.
    #[test]
    fn an_idle_inhibit_ask_is_parked_for_the_runtime_to_drain() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        let create = session::requests::CreateSurface {
            surface: SURFACE_ID,
        };
        shim.send_message(&create.encode(SHIM_SESSION_ID), None)
            .expect("create_surface");
        send_idle_inhibit(&mut shim, Some(SURFACE_ID), session::IdleInhibitState::Held);
        process_n(&mut server, &mut scene, &mut core, 2).expect("both are legal");

        let ask = server
            .take_idle_inhibit_ask()
            .expect("the ask is parked for the runtime");
        assert_eq!(ask.surface, Some(SURFACE_ID));
        assert_eq!(ask.state, session::IdleInhibitState::Held);
        assert!(
            server.take_idle_inhibit_ask().is_none(),
            "the drain empties the slot: an ask is folded in exactly once"
        );

        // The release arrives with a null surface, and it is legal — the
        // object-graph check must not fire on the withdrawal.
        send_idle_inhibit(&mut shim, None, session::IdleInhibitState::Released);
        process_n(&mut server, &mut scene, &mut core, 1).expect("a release is legal");
        let ask = server.take_idle_inhibit_ask().expect("parked");
        assert_eq!(ask.state, session::IdleInhibitState::Released);
        assert_eq!(ask.surface, None);
    }

    /// **An `idle_inhibit` naming a surface this connection never minted is
    /// fatal `invalid_object`** — the razor's first clause, identical to
    /// `pointer_constraint`'s, deliberately: two app-asked requests that name a
    /// surface must not disagree about what naming a surface means.
    #[test]
    fn an_idle_inhibit_over_an_unminted_surface_is_fatal() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        send_idle_inhibit(&mut shim, Some(4242), session::IdleInhibitState::Held);
        let err = process_n(&mut server, &mut scene, &mut core, 1)
            .expect_err("a surface this connection never minted is a violation");
        assert!(
            matches!(
                err,
                ShimFault::Violation(ShimViolation::InvalidObject {
                    object_id: 4242,
                    ..
                })
            ),
            "expected invalid_object, got {err}"
        );
        assert!(
            server.take_idle_inhibit_ask().is_none(),
            "a violating ask must not reach the inhibit table"
        );
    }

    /// **A withdrawal carries a null surface and is perfectly legal.**
    ///
    /// The `kind=none` arm is the whole state machine's withdrawal input, and
    /// its `surface` MUST be null — so the object-graph check above must not
    /// fire on it.
    #[test]
    fn a_withdrawal_with_a_null_surface_is_accepted() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        send_pointer_constraint(&mut shim, 7, None, session::PointerConstraintKind::None);
        process_n(&mut server, &mut scene, &mut core, 1).expect("a withdrawal is legal");
        let ask = server.take_pointer_constraint_ask().expect("parked");
        assert_eq!(ask.kind, session::PointerConstraintKind::None);
        assert_eq!(ask.surface, None);
    }

    /// **An ask before `get_seat` still gets its verdict** (path 16).
    ///
    /// A second, independent reason the pair lives on `vitrin_shim_session`:
    /// the verdict is addressed to the session object (implicit id 1), so a
    /// shim that has not minted its seat is not left waiting. Modelled on
    /// `seat_event_before_get_seat_is_dropped_not_an_error`, which pins the
    /// mirror-image fact for the seat's own events.
    #[test]
    fn a_pointer_constraint_ask_before_get_seat_is_parked_and_the_verdict_still_arrives() {
        let (mut server, mut scene, mut core, mut shim) = setup();
        let create = session::requests::CreateSurface {
            surface: SURFACE_ID,
        };
        shim.send_message(&create.encode(SHIM_SESSION_ID), None)
            .expect("create_surface");
        send_pointer_constraint(
            &mut shim,
            5,
            Some(SURFACE_ID),
            session::PointerConstraintKind::Lock,
        );
        process_n(&mut server, &mut scene, &mut core, 2).expect("legal without a seat");
        assert!(!server.seat_minted(), "no get_seat was ever sent");
        assert!(server.take_pointer_constraint_ask().is_some());

        // ...and the verdict goes out anyway, addressed to the session object.
        server
            .send_pointer_constraint_state(
                5,
                session::PointerConstraintStatus::Inactive,
                &mut |frame| core.send_message(frame, None),
            )
            .expect("the verdict needs no seat to have a destination");
        // Drain configure first: it is the guaranteed-first event.
        let _configure = shim.recv_message().expect("recv").expect("configure");
        let msg = shim.recv_message().expect("recv").expect("the verdict");
        let (object_id, ev) = session::events::PointerConstraintState::decode(&msg.bytes, msg.fd)
            .expect("decodes as the verdict");
        assert_eq!(object_id, SHIM_SESSION_ID);
        assert_eq!(ev.serial, 5);
        assert_eq!(ev.state, session::PointerConstraintStatus::Inactive);
    }
}
