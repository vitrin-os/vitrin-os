// SPDX-License-Identifier: MPL-2.0
//! The flight-recorder log v0 (P1.4.5, issue #29): the journal seed --
//! a JSON-lines structured event log recording handshakes, grant lifecycle
//! transitions, consent decisions, realm launches, and **every** enforcement
//! decision, with an observation digest on every delivered capture and
//! epoch-ready reference fields present-but-null from day one (backward
//! requirement B1).
//!
//! # What this is NOT
//!
//! **Not the signed P6 journal.** No signatures, no hash chain, no tamper
//! evidence, no append-only guarantee beyond what the filesystem gives.
//! This is a debugging aid and the future journal's *schema seed*: PRD Doc
//! 2 §3.1 makes the journal a first-class object ("an append-only signed
//! log handle") and Phase-3 E3.4 builds replay on it. E3.4 is unbuildable
//! retroactively if MVP records do not identify what was observed, so the
//! record shape lands now and the cryptography lands with P6. Nothing in
//! this module is consulted by an authority decision -- the enforcement
//! chokepoint ([`crate::enforcement`]) never reads the recorder, and the
//! recorder never answers a question.
//!
//! # Placement: an observer, never a second voice
//!
//! The recorder sits *outside* the chokepoint. `enforce_use` summarizes its
//! own decision in the returned [`UseOutcome`](crate::enforcement::UseOutcome)
//! -- the seam P1.4.4 left for exactly this -- and the connection server
//! records that summary at the single funnel it already owns
//! (`PrincipalServer::serve_facet_use`). So `enforcement.rs` gains no
//! recorder call at all: authority code stays authority code, and the
//! module's grep-provable single-path test is untouched. Every other
//! emission point follows the same rule -- the recorder is wired at sites
//! that *already* were the single site for the thing being recorded
//! (`handle_hello`'s verify arm, `deliver_resolution`'s flip, `teardown`),
//! so no event can be recorded twice and none can be missed by adding a
//! second path. Realm launches (P1.5.2) are the same shape taken one step
//! further: [`crate::spawn`] takes a `&mut Recorder` as a *required*
//! argument and journals both outcomes in one funnel wrapped around the
//! spawn, so an error path added inside it is covered structurally rather
//! than by remembering to add a call.
//!
//! One [`Recorder`] handle per core process, threaded through
//! `ServerCtx::recorder`; there are deliberately no ad-hoc writes anywhere
//! in the crate.
//!
//! # The entry schema (stable, versioned, snake_case)
//!
//! One JSON object per line, `\n`-terminated. Every line carries the
//! envelope:
//!
//! | field | type | meaning |
//! |---|---|---|
//! | `schema_version` | int | [`SCHEMA_VERSION`]; bumped when a field's *meaning* changes (adding a field does not bump it -- readers must ignore unknown fields) |
//! | `run_id` | string | `"<pid>-<unix-ms-at-start>"`; identifies the run even if two runs share a file |
//! | `seq` | int | strictly increasing from 1 within a run: **the ordering authority** |
//! | `mono_us` | int | microseconds since the recorder opened (monotonic; never jumps) |
//! | `wall_ms` | int | Unix-epoch milliseconds (human orientation only; may jump) |
//! | `kind` | string | the entry kind, one of the [`Event`] variants below |
//!
//! **Clock discipline is deliberately inverted here.** The grant table, the
//! petition registry, and the chokepoint never read a clock -- they take an
//! injected `now`. The recorder does the opposite and reads real time
//! itself, because it records *when the core actually did the thing*: a
//! test (or a future replay harness) that injects a synthetic instant must
//! not be able to write a synthetic timestamp into the log. `seq` -- not
//! either timestamp -- is what a reader orders by.
//!
//! ## Epoch-ready reference fields (B1; consumed by Phase-3 E3.4)
//!
//! Epochs do not exist before Phase 2 (PRD Doc 2 §7: "every observation
//! returns an epoch; every action carries `expected_epoch`"), but the
//! schema slots must exist now or replay cannot be built retroactively.
//! Every `use_decision` entry therefore carries an `epoch` object whose
//! members are all `null` in v0:
//!
//! - `epoch.observed` -- the monotonic epoch token stamping the observation
//!   this entry delivered (capture entries). Phase 2 fills it from the same
//!   token `capture_frame` returns to the agent, so a replay can pair a
//!   logged frame with the tree state it was consistent with.
//! - `epoch.expected` -- the `expected_epoch` an actuation carried
//!   (actuation entries). Phase 2 fills it; Phase 3 replay uses it to
//!   re-check the CAS decision the core made.
//! - `epoch.target` -- the reference the epoch applies to (a semantic-tree
//!   node id once trees exist). Null in v0 for a second, independent
//!   reason: version 1 grants whole-realm authority and has no semantic
//!   tree, so no target finer than the realm is expressible.
//!
//! A `null` here means "this version could not state it", never "it was
//! absent". The fields are on every `use_decision`, capture and actuation
//! alike, so a reader never has to branch on entry kind to find them.
//!
//! ## Observation digests (B1)
//!
//! Every entry for an **admitted capture** carries a `frame` object:
//! `width`, `height`, `stride`, `format` (`"xrgb8888"`, pinned by the IDL
//! in version 1), `bytes`, `digest_alg`, and `digest` (lowercase hex). The
//! digest is computed over **the exact bytes delivered to the agent** --
//! the sealed memfd's contents, after the RGBA→xrgb8888 swizzle -- so a
//! replay can prove that a given frame file is the frame this entry
//! records.
//!
//! **Never sampled.** B1 is "every capture carries a digest", and a sampled
//! digest identifies a sampled session. The digest is therefore computed
//! unconditionally on the capture copy path, inside
//! [`crate::capture::render_frame`], which is the only place holding the
//! delivered bytes without re-reading the memfd. A refused capture has
//! `"frame": null` -- honest: nothing was delivered, so there is nothing to
//! identify.
//!
//! **Trees too (P2.1.6).** An admitted `observe_tree` carries a `tree`
//! object instead: `format` (`"canonical_v1"`), `bytes`, `version` (the
//! `tree_ready.version` served), `base_version` (P2.2.4: the version a delta
//! was taken against, `null` for a full tree), `digest_alg` and `digest`,
//! the digest taken inside [`crate::semantic::render_tree`] over the exact
//! bytes the sealed memfd carries, delta or full, on the same terms as a
//! frame's. Every other entry has
//! `"tree": null`, and a tree entry has `"frame": null`: the two members say
//! which kind of observation was delivered, and neither is overloaded with
//! the other's meaning. `epoch.observed` stays `null` for a tree as well:
//! the tree's version is in `tree.version`, and what an epoch is beyond
//! that is E2.3's to define.
//!
//! **And rows an app was asked for (P2.5.7).** An admitted `request_rows` is
//! `owed` when it is judged: the app has not answered. Its `rows_settled` entry
//! says how it ended, and for rows that were delivered carries the same `tree`
//! object over the exact bytes, and how many rows they are.
//!
//! **The cost, honestly.** One extra linear pass over the frame. Measured
//! on the default 1280x800 headless view (4,096,000 bytes) on a 13th-gen
//! Core i9: ~1.0 ms/frame at ~4 GB/s. For scale, that capture already pays
//! a swizzle pass (4 MB read + 4 MB written) and a 4 MB `write(2)` into the
//! memfd, so the digest is roughly a third of the per-capture copy cost --
//! real, but not the dominant term, and bounded by the grant's own
//! `max_event_rate` ceiling like every other capture cost. The alternative
//! (digest a subset) was rejected outright: it is exactly the shape B1
//! forbids.
//!
//! ## Actuation detail (the other half of "what was done")
//!
//! A capture entry identifies what was *observed* (`frame`, above). The
//! symmetric question -- what was *actuated* -- needs more than the verb:
//! `actuate_pointer` alone cannot distinguish a move from a button press
//! from a scroll, and a reconstruction that cannot tell those apart has
//! not reconstructed anything. Every `use_decision` for an actuation
//! therefore carries an `input` object ([`ActuationDetail`]), on refusals
//! as well as admissions -- what was *attempted* is exactly what a
//! debugging aid is for. Captures carry `"input": null`; they have a
//! `frame` instead.
//!
//! Pointer parameters are recorded **in full**: `x`/`y`, the evdev button
//! code and its pressed/released state, the scroll axis and `value120`.
//! They reconstruct behaviour precisely and leak nothing -- a coordinate
//! is not a secret. (`x`/`y` are the values *as the agent requested
//! them*; an admitted motion outside the realm view is clamped at delivery
//! per the IDL, so a replay pairs these with the view geometry the capture
//! entries already state. They arrive as `i32` on the wire and are
//! recorded as integers.)
//!
//! **Typed text is recorded by shape only, never verbatim -- and there is
//! no flag to change that in v0.** `vitrin_actuator_text.type` carries
//! arbitrary agent-chosen Unicode: passwords, API tokens, private
//! correspondence. Writing it out would make a debugging aid a keylogger
//! and a credential store, which is precisely what the secrecy contract
//! below forbids for *handshake* credentials -- and there is no principled
//! reason the same bytes become safe because they arrived through a
//! different interface. So a text entry states `chars`, `bytes`, and a
//! `digest` over the UTF-8 (same algorithm and tagging as a frame digest):
//! enough to see that something was typed, how much, and whether the same
//! string was typed twice or matches a known corpus -- without the log
//! ever holding the string.
//!
//! An opt-in verbatim flag (the `--consent auto-approve` precedent) was
//! considered and **rejected for v0**, deliberately: a flag is a code path
//! that *can* leak, and adding one to the TCB to serve a debugging
//! convenience nobody has needed yet is the wrong direction. Adding the
//! flag later is additive and reversible; un-leaking a log that already
//! captured a password is neither.
//!
//! ## Secrecy contract (inherited from [`crate::identity`])
//!
//! The recorder MUST NOT contain credential bytes; at most
//! `credential_type` and `credential_bytes` (a length). This module has no
//! way to express a credential -- [`Event::HandshakeRefused`] takes a
//! `usize` length, not bytes -- so the rule is structural, not a
//! convention. [`ActuationDetail::Text`] is built the same way: it holds a
//! length and a digest, and has no field a string could be put in.
//!
//! ## Bounding refusal floods (never at the cost of B1)
//!
//! Every entry costs one synchronous `write(2)` on the compositor thread.
//! For *admitted* uses that cost is bounded by the grant's own
//! `max_event_rate`, and B1 makes it non-negotiable anyway. For
//! **refusals** it is not bounded at all: the chokepoint judges
//! `not_granted` at its very first step, *before* the token bucket, so a
//! facet whose grant never resolved `granted` is refused with no rate
//! ceiling whatsoever -- and nothing downstream supplies one either.
//! Actuation refusals do coalesce on the wire ([`crate::enforcement`]),
//! but that bounds the *wire*: before this, one muted wire refusal still
//! bought a full ~350-byte synchronous write. Capture refusals are not
//! even coalesced, since the IDL mandates one terminal per
//! `capture_frame`. Either way an ungranted principal could grow the disk
//! and stall the compositor for free, at whatever rate it could send.
//!
//! So the recorder keeps a **refusal run** per `(connection, grant, verb,
//! answer)`, and how many repeats of it have been swallowed. The first
//! refusal of a run is written in full; repeats are counted, not written;
//! and the count surfaces as a [`Event::UseRefusalSummary`] when the run
//! ends (an admitted use of that verb on that grant, teardown, shutdown, or
//! its slot being needed after [`REFUSAL_SUMMARY_INTERVAL`] of quiet) or
//! every [`REFUSAL_SUMMARY_INTERVAL`] while it persists, so a *sustained*
//! flood is visible while it happens rather than only in the postmortem.
//!
//! **A different refusal does not end a run** (GHSA-3fgp-rjxf-j6v6). It
//! used to: one run per grant, ended by any change of verb or code, so
//! alternating two verbs wrote one line per request.
//!
//! **Stale answers are folded too.** They are not refusals, but nothing
//! rate-limits them either. The IDL's "never coalesced" is about the wire
//! event, which every one of them still gets; it says nothing about this
//! file. A stale run is the *same* act judged the same way (node, expected
//! epoch, current epoch, cause), so two different stale answers are still
//! two lines. A refused connection is likewise told apart by where it was to,
//! who asked (P2.7.3), what the name led to and why it was refused (P2.7.4).
//!
//! **Neither can be beaten by never repeating.** Node ids, epochs, hosts and
//! grants are the agent's to choose, so distinct runs are bounded as well:
//! a connection has [`MAX_RUNS_PER_CONNECTION`] of them. With all of them
//! in use, a refusal that fits none is only counted, in one
//! [`Event::UseRefusalOverflow`] per interval. A run therefore costs at
//! most two lines per second (its first refusal and a summary), and one
//! connection's refusals at most `2 * MAX_RUNS_PER_CONNECTION + 1`,
//! whatever it sends, plus what its own admitted (hence rate-limited) uses
//! end. The condition is never silent, and every refusal is counted. The
//! egress proxy asks for all realms on one connection, so there each realm
//! has a bound of its own and its overflow line names it: one app's flood
//! does not hide what another app was refused.
//!
//! **B1 is untouched by any of this.** The bounding is reachable only from
//! the [`UseOutcome::Refused`] and [`UseOutcome::Stale`] arms; an `Admitted` entry is never
//! suppressed, never sampled, never aggregated, and always carries its own
//! frame digest. That is asserted directly, not left to inspection
//! (`admitted_captures_are_never_suppressed_by_refusal_bounding`).
//!
//! Verifier-canonical identities ([`PrincipalIdentity`]) are loggable: they
//! are the server's own value, shape-validated at construction. A raw
//! **claimed** identity from a rejected handshake is client-controlled
//! hostile input; it is recorded (an operator debugging a failed handshake
//! needs to see what was presented) but only through the same exact escaper
//! as every other string, and it is never parsed, trusted, or joined
//! against anything. Rejection *causes* are recorded as a fixed class label
//! ([`Event::HandshakeRefused::cause_class`]), never the free-form `Display`
//! text -- which for `UnsupportedScheme` would embed client text a second
//! time.
//!
//! # Decisions this task settles
//!
//! **Digest algorithm: BLAKE3, tagged in the schema.** The rationale for
//! preferring it over SHA-256 (worst-case throughput without SHA-NI) and
//! the `default-features = false, features = ["pure"]` posture (no `std`,
//! no vendored assembly, no C toolchain in the TCB build) are recorded on
//! the dependency in `Cargo.toml`. Not hand-rolled: hand-rolled crypto is
//! the wrong trade even for a non-adversarial digest, and the algorithm tag
//! makes swapping it a schema-visible, additive change.
//!
//! **Write failures degrade loudly; they never halt captures or
//! actuations.** Argued from what v0 *is*. If a recorder write failure
//! blocked new captures and actuations, a full disk would become a denial
//! of authority, and the log would be load-bearing for enforcement --
//! precisely the property the *signed* journal will have and this one
//! explicitly does not. So: the first write error logs `tracing::error!`
//! once, latches the recorder degraded (no write is attempted at capture
//! rate while degraded -- a full disk must not produce an error storm),
//! and counts every entry dropped from then on
//! ([`Recorder::dropped_entries`]). Silence is what is forbidden, not
//! degradation. When P6's signed journal lands, *its* failure policy is a
//! separate decision and may well be fail-closed: a signed journal is
//! evidence, this is a debugging aid.
//!
//! **Degradation is recoverable on a bounded budget -- which is what makes
//! the file-only evidence real.** A latch that could never lift would make
//! the "gap in `seq`" this module used to promise structurally
//! *unproducible*: with no further write ever attempted, dropped entries
//! are always a contiguous **tail**, never an interior hole, so the file
//! just ends -- indistinguishable from `SIGKILL` -- and even the closing
//! `run_ended` naming the loss could never be written. A signal that
//! cannot occur is not a signal. So a degraded recorder retries, on a
//! budget a full disk cannot turn into a storm:
//!
//! - at most [`RECOVERY_ATTEMPTS`] reopen attempts in a burst, never two
//!   within [`RECOVERY_BACKOFF`], and one more earned every
//!   [`RECOVERY_REFILL`] -- so a disk that stays full costs a failed
//!   `write(2)` every [`RECOVERY_REFILL`], not one per capture, and a disk
//!   that is freed is noticed however long it was full. The budget used to
//!   be for the whole run, so a filesystem kept full for 40 seconds
//!   switched the recorder off until shutdown (GHSA-3fgp-rjxf-j6v6);
//! - a successful reopen writes a [`Event::RecordingResumed`] entry
//!   **first**, naming how many entries the gap swallowed, so the hole is
//!   self-describing rather than something a reader must infer;
//! - [`Recorder::finish`] gets one *forced* attempt outside the budget
//!   (shutdown happens once, so a single extra syscall cannot storm), so a
//!   transient failure still ends with a `run_ended` stating the total.
//!
//! What a reader holding **only the file** therefore sees. If recovery
//! ever succeeded: an interior gap in `seq`, an explicit
//! `recording_resumed` naming the loss, and a `run_ended` naming the run
//! total. If the disk stayed full through shutdown: the file ends
//! mid-run with no footer -- honestly conceded here, because that case is
//! genuinely indistinguishable from `SIGKILL` from inside the file alone,
//! and the two `tracing::error!` lines are then the only evidence. The
//! recorder does not pretend otherwise.
//!
//! **Space is reserved ahead of the log, because a realm can fill the disk
//! under it.** The default log is on the filesystem that also holds every
//! realm's writable runtime directory, and moving it would not help: the
//! other candidate, the operator's data partition, holds every realm's
//! `HOME`. So the recorder keeps [`RESERVE_BYTES`] allocated past the end of
//! its file (`fallocate`, `KEEP_SIZE`: the file's length and contents do not
//! change). When an app takes the last free block, the log goes on writing
//! into blocks it already owns, and tops the reserve up again once there is
//! room. A filesystem that cannot do this is said once and the log runs
//! without. What is left at the end of the run is given back.
//!
//! This buys time, not immunity: a realm that keeps the filesystem full for
//! longer than the reserve lasts does degrade the recorder, for as long as
//! it does so. Nothing here caps what a realm may write.
//!
//! **Creation failure at startup is fatal.** A different moment with a
//! different answer: an operator who asked for a flight recorder and cannot
//! have one must learn that before the session starts, not after it is
//! unreconstructable. [`Recorder::create`] returns a typed error and
//! `vitrind` exits non-zero.
//!
//! **Flush policy: one unbuffered `write(2)` per entry, no `fsync`.** The
//! entry is assembled fully in memory and handed to a single `write_all` on
//! a file opened `O_APPEND`.
//!
//! - *Against buffering*: the most valuable entries in a debugging aid are
//!   the ones immediately before the crash, and a `BufWriter` loses exactly
//!   those. With an unbuffered write the bytes are in the kernel before
//!   `record` returns, so a panic, `SIGKILL`, or `abort()` loses **nothing**.
//! - *Against `fsync`*: a debugging aid does not owe the operator a disk
//!   barrier per event; that trades ~1 µs/entry for ~1 ms/entry to defend
//!   against machine-level power loss, which is out of scope here.
//! - *Line atomicity*: one entry is one complete `\n`-terminated line in
//!   one `write` on an `O_APPEND` fd, which POSIX makes atomic with respect
//!   to other appenders -- so even two `vitrind` runs pointed at one file
//!   interleave whole lines, never fragments (and `run_id` tells them
//!   apart).
//! - *Partial lines, and why they cannot poison the next line*: the one
//!   way to get a fragment is a write that succeeds part-way and then
//!   fails (`write_all` loops over short writes, so a nearly-full
//!   filesystem can land a prefix and then `ENOSPC`). Left alone, that
//!   prefix would swallow whatever a *later* appender writes -- gluing
//!   run B's first line onto run A's fragment and producing a line that is
//!   neither a tolerable trailing fragment nor a valid entry, which would
//!   falsify the interleaving property one bullet up. So the failure path
//!   makes one best-effort `write(2)` of a lone `\n`, terminating whatever
//!   landed as its own (invalid) line; recovery likewise prefixes its
//!   first line with `\n` in case even that terminator failed. Two rules
//!   for a reader, both cheap: **tolerate at most one invalid line per
//!   interrupted run, and skip empty lines.** Every other line is a
//!   complete entry.
//!
//! **The file is opened append, never truncated.** A default path carries
//! the pid, so runs get their own files; an operator who deliberately
//! points two runs at one path gets an interleaved-but-parseable log rather
//! than a clobbered one.
//!
//! **Mode `0600` is enforced on the open descriptor, not merely requested
//! at creation.** The log carries verifier-canonical identities, peer uids
//! and pids, realm names and grant rows -- session metadata, not secrets,
//! but nothing to hand out either. `OpenOptions::mode` applies *only when
//! the file is created*, and `create(true)` follows an existing symlink,
//! so a `--recorder` pointed at a pre-existing `0644` file, or at a
//! symlink into a world-readable directory, would silently append all of
//! that with whatever permissions were already there -- the stated
//! justification defeated by the one case it exists for. [`open_append`]
//! therefore `fstat`s the descriptor it just opened, requires a **regular
//! file** (a symlink to a fifo, device, or directory is refused, not
//! written into), and `fchmod`s it to `0600` unconditionally. `fchmod` on
//! the fd, never a path, so there is no TOCTOU window; and because a file
//! this process does not own cannot be `fchmod`ed, a symlink aimed at
//! *someone else's* file fails closed at startup instead of appending to
//! it.
//!
//! **The JSON emitter is hand-rolled** (plan risk R7: no serialization
//! framework in the TCB, and this is a closed set of ~12 entry shapes). Its
//! one sharp edge -- string escaping -- is a single function,
//! [`push_json_string`], exhaustively tested against every C0 control, DEL,
//! quote, backslash, and multi-byte sequence, with round-trip assertions
//! through an in-test JSON reader.
//!
//! # Out of scope (named, not smuggled)
//!
//! Signatures and tamper evidence (P6), replay tooling (E3.4), epochs
//! themselves (Phase 2), log rotation, and any wire-protocol change: the
//! flight recorder is not wire-visible and this task has zero protocol
//! impact.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write as _};
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vitrin_ipc::PeerCred;
use vitrin_protocol::generated::vitrin_actuator_pointer::{Axis, ButtonState};
use vitrin_protocol::generated::vitrin_consent::ConsentState;
use vitrin_protocol::generated::vitrin_grant::{
    Outcome, Persistence as WirePersistence, Refusal, Verb,
};

use crate::egress::ConnectId;
use crate::enforcement::{EgressAsk, EgressAsker, UseKind, UseOutcome};
use crate::grants::{GrantId, HostPins, Issuer, NetSelector, OutOfReach, PersistenceRung, RealmId};
use crate::identity::{PrincipalIdentity, RejectionCause};
use crate::input::SeatInputKind;
use crate::petitions::{ConnectionId, EffectiveAuthority, PetitionId};
use crate::rows::{RowsId, RowsRange};
use crate::spawn::SpawnOrigin;

/// The entry-schema version stamped on every line. Bump only when an
/// existing field's *meaning* changes; adding a field is additive, and a
/// reader must ignore fields it does not know (the same growth rule the
/// wire protocol uses).
pub(crate) const SCHEMA_VERSION: u32 = 1;

/// The observation-digest algorithm tag written as `frame.digest_alg`.
/// Present so the algorithm is swappable without a schema break.
pub(crate) const DIGEST_ALG: &str = "blake3";

/// The version-1 capture pixel format, pinned by the IDL
/// (`vitrin_view.frame_ready`) and written verbatim so a replay never has
/// to infer it.
const FRAME_FORMAT: &str = "xrgb8888";

/// The tree serialization written as `tree.format`: the only `tree_format`
/// entry, and the only one a core serves before a second exists.
const TREE_FORMAT: &str = "canonical_v1";

/// [`Event::GrantRevoked::scope`] for a single named grant (the grants panel,
/// issue #194).
pub(crate) const REVOKE_SCOPE_GRANT: &str = "grant";

/// [`Event::GrantRevoked::scope`] for every grant of one principal (the
/// hold-Esc dead-man switch, P1.7.3).
pub(crate) const REVOKE_SCOPE_PRINCIPAL: &str = "principal";

/// [`Event::GrantRevoked::cause`] for the hold-chord dead-man switch
/// (P1.7.3): a human ended this authority with their own hands.
///
/// Separate from `scope` because the two are genuinely orthogonal, not two
/// spellings of one fact: `scope` says how *wide* the revocation was (one
/// row, or every row of a principal), `cause` says *who or what* decided.
/// A future panel that revokes all of a principal's rows is
/// `scope=principal, cause=panel`, and a replay that had to infer the cause
/// from an adjacent entry would be reading a coincidence of write order.
pub(crate) const REVOKE_CAUSE_DEAD_MAN: &str = "dead_man_chord";

/// [`Event::GrantRevoked::cause`] for a revocation the human took on the
/// grants panel, one grant at a time ([`crate::grants_panel`], issue #194).
pub(crate) const REVOKE_CAUSE_OPERATOR: &str = "operator";

/// How many reopen attempts a degraded recorder may make in a burst. Small:
/// enough that a *transient* failure (a full filesystem the operator
/// cleared, an `EIO` blip) resumes recording promptly and leaves the
/// interior gap the module docs promise.
const RECOVERY_ATTEMPTS: u32 = 8;

/// Minimum monotonic spacing between two recovery attempts, so a fast
/// capture loop cannot spend the burst at once.
const RECOVERY_BACKOFF: Duration = Duration::from_secs(5);

/// How long it takes to earn one recovery attempt back, up to
/// [`RECOVERY_ATTEMPTS`]. This is the long-run cost of a filesystem that
/// stays full, and the longest the recorder stays off after it is freed.
const RECOVERY_REFILL: Duration = Duration::from_secs(30);

/// How much disk the log keeps allocated past its own end (module docs).
/// At roughly 600 bytes an entry this is about 28,000 entries: several
/// minutes of an agent capturing at 60 Hz, hours of an ordinary one.
const RESERVE_BYTES: u64 = 16 * 1024 * 1024;

/// The step the reserve is taken in. Allocating zeroes memory on a tmpfs and
/// happens on the event loop, so it is done in pieces of well under a
/// millisecond.
const RESERVE_STEP: u64 = 1024 * 1024;

/// How often a *persisting* refusal run surfaces its repeat count while it
/// is still running (module docs: a sustained flood must be visible while
/// it happens, not only in the postmortem). One line per interval is what a
/// repeating refusal costs.
const REFUSAL_SUMMARY_INTERVAL: Duration = Duration::from_secs(1);

/// How many refusal runs one connection may have open. More distinct
/// refusals than this at once are only counted (module docs); per
/// connection, so one agent's flood cannot cost another its entries, and per
/// realm for the connections its apps ask for ([`RunsKey`]).
const MAX_RUNS_PER_CONNECTION: usize = 16;

// ---------------------------------------------------------------------------
// Observation digest
// ---------------------------------------------------------------------------

/// The digest identifying one delivered observation (backward requirement
/// B1). Computed over the exact bytes handed to the agent -- see the module
/// docs for why this is unconditional and never sampled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservationDigest([u8; 32]);

impl ObservationDigest {
    /// Digest `bytes` -- the sealed memfd's contents, post-swizzle.
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// Lowercase hex, the schema's `frame.digest` rendering.
    pub fn to_hex(self) -> String {
        let mut out = String::with_capacity(self.0.len() * 2);
        for byte in self.0 {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}

impl std::fmt::Debug for ObservationDigest {
    /// Renders as the tagged schema form so a `{:?}` in a diagnostic and
    /// the log line agree.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{DIGEST_ALG}:{}", self.to_hex())
    }
}

/// Everything a `use_decision` entry states about a frame that was actually
/// delivered: the geometry the agent received plus its digest. Built by the
/// enforcement chokepoint from the `frame_ready` it just sent, so the entry
/// describes the delivered artifact, not the intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservedFrame {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// Size of the sealed memfd -- `stride * height` exactly (IDL).
    pub bytes: u64,
    pub digest: ObservationDigest,
}

/// Everything a `use_decision` entry states about a semantic tree that was
/// actually delivered (P2.1.6): its size, the version it was served at, and
/// its digest. Built by the chokepoint from the `tree_ready` it just sent,
/// exactly as [`ObservedFrame`] is from a `frame_ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservedTree {
    /// Size of the sealed memfd: `tree_ready.size`.
    pub bytes: u64,
    /// `tree_ready.version`: the view's version at which the tree was
    /// current, 0 for the empty tree served when none is stored.
    pub version: u32,
    /// The version a delta was taken against (P2.2.4), `None` for a full
    /// tree: with it, a reader of the journal knows which earlier entry the
    /// observer's tree was built on.
    pub base_version: Option<u32>,
    pub digest: ObservationDigest,
}

// ---------------------------------------------------------------------------
// Actuation detail
// ---------------------------------------------------------------------------

/// What an actuation actually did, beyond naming its verb -- the `input`
/// member of a `use_decision`. See the module docs for the secrecy
/// judgement this type encodes: pointer parameters in full, typed text by
/// shape only.
///
/// The `Text` variant has **no field a string can be put in**, so
/// "the log is not a keylogger" is a property of the type rather than a
/// convention a later edit could quietly drop -- the same structural trick
/// [`Event::HandshakeRefused`] uses for credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActuationDetail {
    /// `vitrin_actuator_pointer.move`, as requested (pre-clamp).
    Motion { x: i64, y: i64 },
    /// `vitrin_actuator_pointer.button`: evdev code plus edge.
    Button { button: u32, pressed: bool },
    /// `vitrin_actuator_pointer.scroll`: axis plus high-resolution value.
    Scroll { axis: Axis, value120: i32 },
    /// `vitrin_layout_arrange.set_fullscreen`: which of the two
    /// arrangements was asked for. The audit question a reader brings to a
    /// layout entry is "what did this principal do to the human's screen",
    /// and the verb alone cannot distinguish filling the output from
    /// giving it back.
    ///
    /// `vitrin_layout_focus.focus` has **no** variant here on purpose: it
    /// takes no argument and names no realm, so the `use_decision` entry's
    /// verb and the grant row it already carries say everything there is
    /// to say. A variant with no fields would be noise in every entry.
    Arrange { fullscreen: bool },
    /// `vitrin_actuator_text.type` -- shape only, never the string.
    Text {
        /// Unicode scalar values, the unit a human reasons in.
        chars: u64,
        /// UTF-8 bytes, the unit the wire and the digest agree on.
        bytes: u64,
        /// Over the UTF-8 bytes: identifies the string without holding it.
        digest: ObservationDigest,
    },
    /// `vitrin_actuator_pointer.click_node` (P2.3.2): the node and the
    /// epoch the agent observed it at. The point it landed on is the core's
    /// own derivation from the tree, so it is not the request's to record.
    ClickNode { node: u32, expected_epoch: u32 },
    /// `vitrin_actuator_pointer.reveal_node` (P2.3.9): the node and the
    /// epoch, as [`Self::ClickNode`]. Whether the app scrolled is not known
    /// here; the next tree's bounds say it.
    RevealNode { node: u32, expected_epoch: u32 },
    /// `vitrin_view.request_rows` (P2.5.7): the one observation that asks for
    /// something in particular. What it delivered is in the entry it settles
    /// with ([`Event::RowsSettled`]).
    RequestRows(RowsRange),
    /// `vitrin_actuator_text.type_into` (P2.3.2): the node, the epoch, and
    /// the text by shape only, exactly as [`Self::Text`].
    TypeInto {
        node: u32,
        expected_epoch: u32,
        chars: u64,
        bytes: u64,
        digest: ObservationDigest,
    },
}

impl ActuationDetail {
    /// Summarize one use's payload, or `None` for a capture (which has a
    /// `frame` instead).
    ///
    /// Lives here rather than in [`crate::enforcement`] on purpose: what
    /// the recorder may write down is the recorder's judgement, so the
    /// secrecy decision sits in the module whose docs argue it, and the
    /// chokepoint keeps knowing nothing about a log existing.
    pub fn of(kind: &UseKind) -> Option<Self> {
        match kind {
            // A capture has a `frame` instead; a launch has no payload at
            // all -- `vitrin_launcher.launch` takes no arguments, which is
            // the security property rather than an economy (the template
            // names the program and no command ever crosses the wire), so
            // there is nothing for the log to summarize beyond the verb
            // the `use_decision` entry already names.
            //
            // A **designation** ask has its own settlement entry
            // ([`Event::DesignationSettled`]), which says what was picked.
            // An **egress** connection is described by the entry's
            // `connect` member instead ([`write_connect`]): its host is a
            // string of any length up to the wire's bound, and this type is
            // small and `Copy`.
            //
            // A **tree observation** (P2.1.6) has a `tree` instead, for the
            // reason a capture has a `frame`: what an observation did is
            // identified by what it delivered.
            UseKind::Capture
            | UseKind::ObserveTree { .. }
            | UseKind::Launch
            | UseKind::LayoutFocus
            | UseKind::Designate(_)
            | UseKind::Egress(_) => None,
            UseKind::LayoutArrange(mode) => Some(Self::Arrange {
                fullscreen: matches!(mode, crate::enforcement::LayoutMode::Fullscreen),
            }),
            UseKind::RequestRows(ask) => Some(Self::RequestRows(ask.range)),
            UseKind::ClickNode(act) => Some(Self::ClickNode {
                node: act.node,
                expected_epoch: act.expected_epoch,
            }),
            UseKind::RevealNode(act) => Some(Self::RevealNode {
                node: act.node,
                expected_epoch: act.expected_epoch,
            }),
            UseKind::TypeInto(act, text) => Some(Self::TypeInto {
                node: act.node,
                expected_epoch: act.expected_epoch,
                chars: text.chars().count() as u64,
                bytes: text.len() as u64,
                digest: ObservationDigest::of(text.as_bytes()),
            }),
            UseKind::Pointer(input) | UseKind::Text(input) => match input {
                // The wire carries `i32` and the intake widens it, so the
                // narrowing is exact for every value that can reach here.
                SeatInputKind::Motion { x, y } => Some(Self::Motion {
                    x: *x as i64,
                    y: *y as i64,
                }),
                SeatInputKind::Button { button, state } => Some(Self::Button {
                    button: *button,
                    pressed: matches!(state, ButtonState::Pressed),
                }),
                SeatInputKind::Scroll { axis, value120 } => Some(Self::Scroll {
                    axis: *axis,
                    value120: *value120,
                }),
                SeatInputKind::Text { text } => Some(Self::Text {
                    chars: text.chars().count() as u64,
                    bytes: text.len() as u64,
                    digest: ObservationDigest::of(text.as_bytes()),
                }),
                // Physical key input never reaches a facet use (the agent
                // text path is `Text`); typed and shape-only if it ever
                // does, so no future variant can leak by default.
                SeatInputKind::Key { .. } => None,
                // Nor can the version-2 physical classes (WS-E.4.2, issue
                // #222). No actuator mints a relative delta or a gesture --
                // `vitrin_actuator_pointer.move` is absolute and no verb
                // grants a gesture at all -- so a use carrying one is
                // unconstructible today. Listed rather than caught by a
                // wildcard so that whoever adds the actuator half has to
                // decide here what an audit entry may say about it, which is
                // this function's whole reason for living in the recorder.
                // A reveal is `UseKind::RevealNode`, summarized above.
                SeatInputKind::RevealNode { .. }
                | SeatInputKind::RelativeMotion { .. }
                | SeatInputKind::GestureBegin { .. }
                | SeatInputKind::GestureSwipeUpdate { .. }
                | SeatInputKind::GesturePinchUpdate { .. }
                | SeatInputKind::GestureEnd { .. } => None,
            },
        }
    }
}

/// The connection an `egress` use asked for, and nothing for any other verb.
/// The host is text a client or an app chose: escaped, never parsed. What it
/// was looked up to be is there when it was (P2.7.4): the addresses, or why
/// there were none.
fn write_connect(out: &mut String, connect: Option<&EgressAsk>) {
    let Some(ask) = connect else {
        return;
    };
    open_object(out, "connect");
    field_str(out, "host", &ask.endpoint.host);
    field_u64(out, "port", u64::from(ask.endpoint.port));
    match &ask.asker {
        EgressAsker::Principal => field_str(out, "asked_by", "principal"),
        EgressAsker::Realm(realm) => {
            field_str(out, "asked_by", "realm");
            field_display(out, "realm", realm);
        }
    }
    match ask.found() {
        Some(Ok(addresses)) => field_addresses(out, "resolved_addrs", addresses),
        Some(Err(reason)) => field_str(
            out,
            "lookup_failed",
            vitrin_protocol::terminals::egress_failure_label(*reason),
        ),
        None => {}
    }
    close_object(out);
}

/// Why a refused connection was outside its grant, and nothing for any other
/// refusal: `name_not_in_grant`, or `address_not_in_pin` for a rebind.
fn write_reach(out: &mut String, reach: Option<OutOfReach>) {
    if let Some(why) = reach {
        field_str(out, "refusal_reason", why.label());
    }
}

/// The `input` member of a `use_decision`: what the actuation did, or an
/// explicit `null` for a capture.
fn write_input(out: &mut String, detail: Option<ActuationDetail>) {
    let Some(detail) = detail else {
        return field_null(out, "input");
    };
    open_object(out, "input");
    match detail {
        ActuationDetail::Motion { x, y } => {
            field_str(out, "action", "move");
            field_i64(out, "x", x);
            field_i64(out, "y", y);
        }
        ActuationDetail::Button { button, pressed } => {
            field_str(out, "action", "button");
            field_u64(out, "button", u64::from(button));
            field_bool(out, "pressed", pressed);
        }
        ActuationDetail::Scroll { axis, value120 } => {
            field_str(out, "action", "scroll");
            field_str(out, "axis", axis_label(axis));
            field_i64(out, "value120", i64::from(value120));
        }
        ActuationDetail::Arrange { fullscreen } => {
            field_str(out, "action", "set_fullscreen");
            field_bool(out, "fullscreen", fullscreen);
        }
        ActuationDetail::Text {
            chars,
            bytes,
            digest,
        } => {
            field_str(out, "action", "type");
            // Shape and identity only -- module docs. There is deliberately
            // no `text` member, in any version-1 configuration.
            field_u64(out, "chars", chars);
            field_u64(out, "bytes", bytes);
            field_str(out, "digest_alg", DIGEST_ALG);
            field_str(out, "digest", &digest.to_hex());
        }
        // The node and the epoch are in the entry's `epoch` object
        // (`write_epoch_reference`), the slot B1 kept for them.
        ActuationDetail::ClickNode { .. } => field_str(out, "action", "click_node"),
        ActuationDetail::RevealNode { .. } => field_str(out, "action", "reveal_node"),
        ActuationDetail::RequestRows(range) => {
            field_str(out, "action", "request_rows");
            field_u64(out, "first", u64::from(range.first));
            field_u64(out, "count", u64::from(range.count));
        }
        ActuationDetail::TypeInto {
            chars,
            bytes,
            digest,
            ..
        } => {
            field_str(out, "action", "type_into");
            field_u64(out, "chars", chars);
            field_u64(out, "bytes", bytes);
            field_str(out, "digest_alg", DIGEST_ALG);
            field_str(out, "digest", &digest.to_hex());
        }
    }
    close_object(out);
}

// ---------------------------------------------------------------------------
// Entry kinds
// ---------------------------------------------------------------------------

/// The requested authority of one petition, exactly as the wire stated it
/// (before admission resolves the `0` defaults) -- what
/// [`Event::PetitionRequested`] records.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RequestedAuthority {
    pub verbs: Verb,
    pub persistence: WirePersistence,
    /// Wire-shaped: `0` = bounded by the rung.
    pub expiry_ms: u32,
    /// Wire-shaped: `0` = the server's default ceiling.
    pub max_event_rate: u32,
    /// The reserved constraint bits (`0` in every compliant version-1
    /// petition; a set bit resolves `unsupported`).
    pub flags: u32,
}

/// One recordable event. Borrowed throughout: an entry is serialized
/// immediately and never retained, so nothing is cloned to record it.
///
/// The set is closed by design (the hand-rolled emitter, plan risk R7);
/// adding a kind means adding a variant, a `kind` label, and a body writer
/// -- three edits the compiler forces together.
#[derive(Debug)]
pub(crate) enum Event<'a> {
    /// The run's header line: what produced this log.
    RunStarted {
        pid: u32,
        core_version: &'a str,
        /// `interactive` or `auto-approve` -- the loudly-flagged policy
        /// (plan risk R6) belongs in the reconstruction.
        consent_policy: &'a str,
        /// What the operator selected: `default` or `off` (P2.6.2, #186).
        isolation: &'a str,
        /// The confinement mechanisms **this build** applies, and therefore
        /// refuses to start without. A build constant, so it varies between
        /// two logs from two versions and not between two runs of one.
        isolation_floor: &'a str,
        /// The strongest tier **this machine** measured. A kernel fact, so it
        /// varies between two machines and not between two runs on one.
        isolation_ceiling: &'a str,
    },
    /// The run's footer line, written on a clean shutdown.
    RunEnded {
        /// Entries lost after a write failure latched the recorder
        /// degraded (module docs: loud degradation, never silence).
        dropped_entries: u64,
    },
    /// The log resumed after a write failure: the first line written past
    /// the gap, so the hole in `seq` immediately before it is
    /// self-describing rather than something a reader must infer.
    RecordingResumed {
        /// Entries lost so far this run -- the gap's size.
        dropped_entries: u64,
        /// Which recovery attempt this was (1-based), against the run's
        /// [`RECOVERY_ATTEMPTS`] budget.
        attempt: u32,
    },
    /// A `hello` bound a principal: the verifier-canonical identity is now
    /// what every grant row and enforcement decision keys on.
    HandshakeBound {
        connection: ConnectionId,
        peer: PeerCred,
        identity: &'a PrincipalIdentity,
        credential_type: &'a str,
        /// Length only -- **never** the bytes (secrecy contract).
        credential_bytes: usize,
    },
    /// A `hello` was refused. Wire-uniform `auth_failed`; the class here is
    /// the log's private cause taxonomy.
    HandshakeRefused {
        connection: ConnectionId,
        peer: PeerCred,
        /// A fixed label from [`auth_cause_class`] -- never free-form
        /// `Display` text, which can embed client-controlled strings.
        cause_class: &'static str,
        /// Client-controlled hostile input: escaped exactly, never trusted.
        claimed_identity: &'a str,
        /// Also client-controlled; same treatment.
        credential_type: &'a str,
        /// Length only -- **never** the bytes (secrecy contract).
        credential_bytes: usize,
    },
    /// A petition reached admission: what it asked for. Emitted before the
    /// policy decision, so a `busy`/`unsupported`/`unavailable` refusal
    /// still leaves a record of the request.
    PetitionRequested {
        connection: ConnectionId,
        identity: &'a PrincipalIdentity,
        /// The name the realm handle was minted with -- client-controlled
        /// until admission judges it.
        realm_name: &'a str,
        grant_wire_id: u32,
        consent_wire_id: u32,
        /// Empty = whole realm; any other value resolves `unsupported` in
        /// version 1. Client-controlled.
        resource: &'a str,
        /// Every endpoint `resource` stands for, for an `egress` petition this
        /// core serves and no other (P2.7.5). It may name a template, and what
        /// the name stood for is in a file that can change after the run. It is
        /// here and not on the outcome, because a human who said no, or never
        /// answered, was shown the same list.
        endpoints: &'a [NetSelector],
        requested: RequestedAuthority,
    },
    /// A consent-prompt lifecycle transition (`queued`/`shown`/`closed`).
    ConsentTransition {
        connection: ConnectionId,
        consent_wire_id: u32,
        state: ConsentState,
        /// The pending-petition id once one exists (`None` for a policy
        /// resolution that never pended).
        petition: Option<PetitionId>,
    },
    /// A petition resolved: the outcome, and for `granted` the **effective**
    /// authority the row states (possibly narrower than requested) plus the
    /// row id authority is now keyed by.
    PetitionResolved {
        connection: ConnectionId,
        grant_wire_id: u32,
        outcome: Outcome,
        /// `Some` exactly for `granted`.
        effective: Option<EffectiveAuthority>,
        /// The grant-table row minted at this instant; `Some` exactly for
        /// `granted`.
        grant_id: Option<GrantId>,
        /// Which consent path decided; `Some` exactly for `granted`.
        issuer: Option<Issuer>,
        /// The addresses each host of an `egress` grant leads to (P2.7.4),
        /// `None` for every other: what later connections are compared with.
        pinned: Option<&'a HostPins>,
    },
    /// One enforcement-chokepoint decision -- allowed or refused, capture
    /// or actuation. The B1 fields (`frame`, `epoch`) live here.
    UseDecision {
        connection: ConnectionId,
        /// The facet object the request arrived on.
        facet_wire_id: u32,
        /// The co-minted grant handle (`refused` addresses it).
        grant_wire_id: u32,
        /// The verb exercised -- one bit, by construction (one facet, one
        /// verb).
        verb: Verb,
        /// The grant-table row behind the facet's handle, as the caller
        /// resolved it before the chain ran. `None` for a facet whose
        /// grant never resolved `granted` -- which has no row at all, and
        /// is exactly the `not_granted` case. Carried separately from
        /// [`UseOutcome`] so a *refused* use still names the row it was
        /// judged against (a rate-limited or revoked use has one; the
        /// outcome alone does not report it).
        grant_row: Option<GrantId>,
        /// What the actuation did -- `None` for a capture, which carries a
        /// `frame` instead. Present on refusals too: what was *attempted*
        /// is exactly what a debugging aid is for.
        detail: Option<ActuationDetail>,
        /// The connection asked for, on an `egress` use and no other (P2.7.3):
        /// where to, and whether the grant's holder or an app asked. Present
        /// on refusals too.
        connect: Option<&'a EgressAsk>,
        outcome: &'a UseOutcome,
    },
    /// Repeats of a refusal run that were counted rather than written
    /// individually (module docs: bounding a refusal flood without ever
    /// letting the condition go silent). Never emitted for an admitted
    /// use -- B1 forbids aggregating those.
    UseRefusalSummary {
        connection: ConnectionId,
        grant_wire_id: u32,
        /// The row the run was judged against; `None` for a facet whose
        /// grant never resolved `granted` -- the `not_granted` flood.
        grant_row: Option<GrantId>,
        verb: Verb,
        /// The connection the run was refusing, for an `egress` run.
        connect: Option<EgressAsk>,
        answer: RunAnswer,
        /// Refusals swallowed since the last line written for this run.
        repeats: u64,
        /// Refusals in the run so far, including the one written in full.
        total: u64,
    },
    /// Refused or stale uses that fit none of their connection's
    /// [`MAX_RUNS_PER_CONNECTION`] open runs, and were therefore counted
    /// without saying which grant, verb or answer they were (module docs).
    UseRefusalOverflow {
        connection: ConnectionId,
        /// The realm whose apps asked for them; `None` for the connection's
        /// own.
        realm: Option<RealmId>,
        /// Counted since the last line of this kind for the two above.
        repeats: u64,
        /// Counted over the connection's life.
        total: u64,
    },
    /// One routed seat event the core delivered to the realm's shim, tagged
    /// with the origin intake bound (backward requirement B2). This is the
    /// audit half of the input path: [`crate::input::SeatDelivery`] makes the
    /// physical-vs-agent distinction unforgeable through the type system, and
    /// this entry is what makes it *auditable after the fact* -- an unforgeable
    /// tag nobody records is a guarantee you cannot investigate an incident
    /// with.
    ///
    /// **Shape only, never payload**: the event *kind* and its origin, with no
    /// coordinates, keysym, or typed bytes. An agent's own actuations are
    /// already reproduced in full by [`Event::UseDecision`] at the chokepoint;
    /// what this adds is the delivery-point record (post-routing -- what
    /// actually went to the shim's seat) and, once physical input exists
    /// (Phase 3), the origin of events that never cross a chokepoint at all.
    /// Recording raw keysyms or typed bytes here would make the recorder a
    /// keylogger, which the secrecy contract [`ActuationDetail`] documents
    /// forbids.
    SeatDelivered {
        /// **Which realm's app received it** -- the one fact that makes this
        /// entry answerable rather than merely present. Chosen at *runtime*
        /// by whichever addressing rule the event answers to: an agent's
        /// actuation goes to the realm its grant names, a human's physical
        /// input to the realm their attention is bound to
        /// (`session::route_seat` and `session::physical_seat_target`).
        /// Physical input crosses no chokepoint at all, so for half these
        /// entries there is no grant row to derive a realm from; without this
        /// field the journal can say a keystroke was delivered and not which
        /// app got it, which is not an audit trail.
        realm: &'a RealmId,
        /// The seat event kind -- `motion`/`button`/`scroll`/`key`/`text`,
        /// from [`crate::input::SeatDelivery::event_label`].
        event: &'static str,
        /// `physical` or `emulated`: the tag intake bound, never reconstructed
        /// here (B2).
        origin: &'static str,
    },
    /// **One designation, settled** (P2.6.6, issue #190): what a human
    /// chose, what the core opened, and whether the agent ever received it.
    ///
    /// # Why the descriptor's identity is on this line and not derivable
    ///
    /// `(st_dev, st_ino)` is `fstat`'d off the descriptor the core actually
    /// opened, once, at the moment it opened it. Nothing else in the journal
    /// can reconstruct it: a path would be a *name*, and re-resolving a name
    /// after the fact is exactly the race the picker exists to close, so an
    /// entry that recorded one would be recording a claim about whatever that
    /// name points at when someone reads the log rather than about the inode
    /// the human approved.
    ///
    /// # An abandoned descriptor is journalled too, and that is the point
    ///
    /// [`Self::delivered`] is false for a descriptor the core opened and then
    /// closed -- the wake produced no turn, the agent disconnected, the realm
    /// died, a write failed. That is a designation **the human made and the
    /// agent never received**, and it must not be silent: a session where the
    /// human handed over a file and the handover failed is not the same
    /// session as one where they never handed it over, and only this field
    /// separates them.
    ///
    /// The corollary is the rule this entry is written to keep: a line saying
    /// `allowed` must never name a descriptor no client received. It does not
    /// -- `allowed` lives on [`Self::UseDecision`], which names no descriptor
    /// at all, and this entry names one and says plainly whether it arrived.
    DesignationSettled {
        connection: ConnectionId,
        /// The core's opaque id, matching the terminal's `designation_id`.
        designation: crate::designation::DesignationId,
        /// The principal that asked -- named rather than joined through the
        /// connection, because "who now holds this file" is what this entry
        /// exists to answer.
        principal: &'a PrincipalIdentity,
        /// The realm the ask was for. A file was delivered into it; a
        /// directory was not (`delivered_agent_only`).
        realm: &'a RealmId,
        /// The grant row the ask was admitted under, and re-judged against at
        /// the instant of delivery.
        grant_id: GrantId,
        /// `file` or `directory`.
        ///
        /// **Named `target`, not `kind`.** Every entry already carries a
        /// top-level `kind` naming the *event type*, and a second `kind`
        /// inside one produced a duplicate JSON key -- a line no strict reader
        /// will parse at all. Found by this module's own round-trip test
        /// rather than in a log somebody was trying to read during an
        /// incident.
        target: &'static str,
        /// `read` or `read_write` -- the **effective** access, which may be
        /// narrower than the ask.
        mode: &'static str,
        /// The device and inode the descriptor actually opened. `None` when
        /// no descriptor was ever opened, which is every refusal.
        dev_ino: Option<(u64, u64)>,
        /// Whether the agent received it. See the second section above.
        delivered: bool,
        /// The one-word outcome: `delivered`, `delivered_agent_only` for a
        /// directory (the realm is never sent one), or the refusal that stood
        /// in for it (`cancelled`, `timed_out`, `unresolvable`,
        /// `authority_died`, `realm_died`, `connection_gone`, `no_turn`,
        /// `send_failed`).
        ///
        /// **`busy` is deliberately not in that list.** The ledger's busy
        /// refusal happens before a ticket is minted, so there is no
        /// obligation for this entry to describe; the client is answered
        /// `vitrin_powerbox.refusal busy` on its facet and the chokepoint's
        /// own `use_decision` line is the record. Naming it here would be a
        /// word a reader could grep for and never find.
        outcome: &'static str,
    },
    /// The egress proxy answered the core's greeting (P2.7.3, issue #197).
    /// `connection` is the id its own `use_decision` entries carry: the ones
    /// for connections an app asked for that no grant covers. Its
    /// `connection_teardown` is the other end.
    EgressProxyAttached { connection: ConnectionId },
    /// How a principal's admitted `request_connect` ended (P2.7.3): the entry
    /// its `owed` [`Self::UseDecision`] is joined to by `connect_id`, for the
    /// reason [`Self::DesignationSettled`] gives.
    ConnectSettled {
        connection: ConnectionId,
        connect: ConnectId,
        grant_id: GrantId,
        /// `connected`; what the far end did (`refused`, `unreachable`,
        /// `timed_out`, `resolution_failed`); why the core handed nothing over
        /// (`revoked`, `expired`, `internal`); or `connection_gone`.
        outcome: &'static str,
    },
    /// How an admitted `request_rows` ended (P2.5.7), joined to its
    /// `use_decision` by `rows`.
    RowsSettled {
        connection: ConnectionId,
        rows: RowsId,
        grant_id: GrantId,
        /// `ready`; why there were none (`not_offered`, `timed_out`, `busy`,
        /// `gone`, `internal`); that the grant ended first (`revoked`,
        /// `expired`); or `connection_gone`.
        outcome: &'static str,
        /// How many rows were delivered, and the payload they were in.
        delivered: Option<(u32, ObservedTree)>,
    },
    /// A `once` grant's single use was consumed by an admitted use: the
    /// active-to-spent lifecycle transition.
    GrantSpent {
        connection: ConnectionId,
        grant_id: GrantId,
    },
    /// The proactive expiry sweep found this row dead without a use
    /// ([`GrantTable::expire_due`](crate::grants::GrantTable::expire_due)).
    GrantExpired { grant_id: GrantId },
    /// A grant was revoked (the grants panel, or the hold-Esc dead-man switch).
    GrantRevoked {
        grant_id: GrantId,
        /// `active_to_revoked`, or `spent_to_revoked` for a `once` grant ended
        /// on the grants panel while the file request that spent it was open.
        transition: &'static str,
        /// `grant` for a single revoke, `principal` for the sweep over one
        /// principal's rows.
        scope: &'static str,
        /// What decided ([`REVOKE_CAUSE_DEAD_MAN`] /
        /// [`REVOKE_CAUSE_OPERATOR`]) -- so each line says why on its own
        /// rather than by adjacency to another entry.
        cause: &'static str,
    },
    /// The human held the dead-man chord to completion (P1.7.3): every
    /// delegated authority in the session was revoked and every pending
    /// petition denied, on a physical gesture nothing can veto.
    ///
    /// Written **before** the `grant_revoked` lines it explains, and written
    /// **even when it revoked nothing**. The second half is the load-bearing
    /// one: a session where the human hit the off-switch and it had no
    /// authority to destroy would otherwise be indistinguishable, from the
    /// log alone, from one where they never touched it -- so "the switch
    /// works" would be unverifiable exactly when it mattered most.
    DeadManTriggered {
        /// The configured chord's name (`esc`), from a closed vocabulary
        /// ([`crate::deadman::Chord`]) -- never free-form text.
        chord: &'static str,
        /// How long the key was **measured** to be held when the switch
        /// fired, not how long it was configured to need. A late elapse
        /// check (a coalesced timer, a stalled frame) reports the real
        /// number; a replay reading the configured one would be reading a
        /// value nobody observed.
        held_ms: u64,
        /// Rows this gesture newly revoked; each also gets its own
        /// `grant_revoked` line.
        revoked_grants: usize,
        /// Pending petitions this gesture denied. They resolve through the
        /// ordinary human-decision path, so each appears in its own
        /// `petition_resolved` entry at delivery.
        denied_petitions: usize,
    },
    /// The human tapped the core's **attention key** (WS-E.1.7, issue #232).
    ///
    /// Written for **every** press the gate admitted, whether or not it opened
    /// a window, and that second half is load-bearing for the same reason
    /// [`Event::DeadManTriggered`]'s is: a session where the human pressed the
    /// key and nobody held layout authority would otherwise be
    /// indistinguishable, from the log alone, from one where they never
    /// touched it — so "the key works" would be unverifiable exactly when
    /// somebody is trying to find out why their switch did nothing.
    ///
    /// An emulated key carrying the chord's keysym produces **no** entry,
    /// because it never reaches the gate's press arm at all
    /// ([`crate::attention::AttentionSignal::gate_event`]'s origin check).
    AttentionPressed {
        /// The configured chord's name (`super`), from a closed vocabulary
        /// ([`crate::attention::AttentionChord`]) -- never free-form text.
        chord: &'static str,
        /// Whether a window actually opened. `false` when the `attention`
        /// event reached nobody: a window no principal may claim is not open,
        /// and recording it as one would overstate what the human's gesture
        /// did.
        opened: bool,
        /// How many live **connections** were sent the event.
        ///
        /// Deliberately not the same number as the delivered-to set's size,
        /// and the difference matters when reading a journal: the set that may
        /// claim the window is keyed by **principal**, while this counts the
        /// sockets the event went out on. One identity holding two connections
        /// — which the delivery filter allows on purpose — is two here and one
        /// there. Read this as "how loudly did the press go out", never as
        /// "how many parties may now claim it"; for the latter, the
        /// `AttentionClaimed` entry names the principal that actually did.
        notified: usize,
    },
    /// One layout use **spent the human's attention window** (WS-E.1.7): step
    /// 5c would have refused it `preempted` and the exemption suppressed that.
    ///
    /// Recorded beside [`Event::GrantSpent`], from the chokepoint's returned
    /// outcome and never from inside it, so the journal exists without a third
    /// code path through the enforcement chain. One press produces at most one
    /// of these, which is what makes "did the human's own switch land, or did
    /// somebody else's" answerable from the log — the single narrowing
    /// available against a session-wide window (issue #232 decision 10).
    AttentionClaimed {
        connection: ConnectionId,
        /// The principal that spent it -- named explicitly rather than left to
        /// be joined through the connection, because "who took the human's
        /// press" is the question this entry exists to answer.
        principal: &'a PrincipalIdentity,
        /// The grant row the admitted use was under.
        grant_id: GrantId,
        /// Which layout verb spent it.
        verb: Verb,
    },
    /// One grant row deleted outright by connection teardown -- the way a
    /// version-1 grant most commonly dies (they die with their
    /// connection).
    ///
    /// Named per row for the same reason revocation and expiry are: an
    /// E3.4 replay reconstructs the grant table by applying lifecycle
    /// transitions, and a bare count on the teardown line says *how many*
    /// authorities died without saying *which*. Teardown was the one
    /// transition still leaving no per-row line; it no longer is. The
    /// count on [`Event::ConnectionTeardown`] stays, as the summary it
    /// always was.
    GrantRemoved {
        connection: ConnectionId,
        grant_id: GrantId,
    },
    /// A resolution this core decided was **not delivered** to its
    /// connection -- and therefore appears in no `petition_resolved`
    /// entry, because no authority changed.
    ///
    /// The decision is consumed from the pending registry *before*
    /// delivery is attempted, so a refused delivery destroys it: the
    /// petition is gone from the registry, the handle never resolves, and
    /// without this entry a human's yes or no would be unrecoverable from
    /// the log. Recorded from one place --
    /// `PrincipalServer::deliver_resolution`'s error funnel -- so every
    /// refusal reason, present and future, is covered structurally rather
    /// than by remembering to add a call.
    PetitionUndelivered {
        /// The connection the resolution was addressed to (not
        /// necessarily the one that refused it -- see `reason`).
        connection: ConnectionId,
        grant_wire_id: u32,
        /// What was decided, so the yes/no survives.
        outcome: Outcome,
        /// The authority a granted decision would have conferred.
        effective: Option<EffectiveAuthority>,
        /// Which consent path decided; `Some` exactly for `granted`.
        issuer: Option<Issuer>,
        /// A fixed class label, never free-form `Display` text.
        reason: &'static str,
    },
    /// A realm's app was launched (P1.5.2): the identity-at-fork moment.
    /// The reconstruction needs it because every later realm fact -- which
    /// process painted, what a capture observed -- hangs off this pid, and
    /// because *what the trusted core executed* is the single most
    /// security-relevant act of a session.
    RealmSpawned {
        realm: &'a RealmId,
        /// The realm's pid.
        ///
        /// **Corrected by P2.6.2 (#186):** at `--isolation=default` this is
        /// the *supervisor*, not the shim. The shim's own host pid is
        /// `isolation.shim_host_pid`, and the two differ because
        /// `unshare(CLONE_NEWPID)` does not move the caller -- something has
        /// to fork to produce PID 1, and the process the core's `Child` names
        /// is the forker. At `--isolation=off` it is still the shim.
        pid: u32,
        /// **Who asked** (WS-E.1.1, issue #207): startup, or a named
        /// principal exercising a named grant.
        ///
        /// The single most security-relevant act of a session used to be
        /// journaled without an asker, because until `realm_launch` was
        /// served there could only be one: the core forked what
        /// `realm.toml` said and nothing on the wire could make it fork
        /// anything. That is no longer true, and a log that could not
        /// answer "who started this app" would be missing the fact the
        /// whole verb exists to make attributable.
        ///
        /// Not an `Option`, and [`crate::spawn::spawn_realm`] takes the
        /// same type: a spawn with no stated origin is unwritable rather
        /// than merely discouraged. The identity is the *verifier-
        /// canonical* one bound at `hello`, never client-claimed text.
        origin: SpawnOrigin<'a>,
        command: &'a Path,
        /// The realm's private runtime directory (mode `0700`) -- where the
        /// app-facing socket the child's `WAYLAND_DISPLAY` names lives.
        runtime_dir: &'a Path,
        /// Environment variable **names** passed through from the core's
        /// environment -- never their values. A value is whatever the
        /// operator's session holds (`SSH_AUTH_SOCK`, an API token in a
        /// generously-configured allowlist) and the log's secrecy contract
        /// applies to it exactly as it does to credential bytes.
        env_allow: &'a [String],
        /// **What confined this realm, split into what the core read from
        /// the kernel and what the child said** (P2.6.2, #186, D-036(10)).
        ///
        /// Extending this entry rather than adding a second event, because
        /// `SpawnRecord`'s `#[must_use]` plus its aborting `Drop` is the
        /// machinery that makes the entry inescapable, and a second event
        /// would be a second obligation with none of it.
        isolation: &'a crate::spawn::IsolationFacts,
    },
    /// A realm's app could not be launched. Recorded because a refusal is
    /// the *fail-closed* outcome: nothing was created, so nothing else in
    /// the log would otherwise say the realm was ever meant to run.
    RealmSpawnFailed {
        realm: &'a RealmId,
        /// Who asked, on exactly [`Event::RealmSpawned`]'s terms. A refused
        /// launch is as attributable as an admitted one -- more so, since
        /// a principal that repeatedly makes the core try and fail to fork
        /// is the shape a reader is looking for.
        origin: SpawnOrigin<'a>,
        command: &'a Path,
        /// A fixed label from [`crate::spawn::SpawnError::cause_class`] --
        /// never free-form `Display` text, per this log's convention.
        cause_class: &'static str,
    },
    /// A realm lost its surface (P1.5.3): its shim connection ended, or its
    /// process did, and the realm is over -- the MVP has no restart policy.
    ///
    /// **The security-relevant half of a realm's death**, and the reason it
    /// is a separate entry from [`Event::RealmExited`] rather than one entry
    /// carrying an exit status. This is the instant the surface left the
    /// scene and every subsequent capture began refusing `no_surface`; the
    /// exit status may not be known yet (a shim that closes its core
    /// connection but keeps running is dead to the core for a whole grace
    /// period before it is a corpse), and a log that waited for it would
    /// leave the authority-visible transition unrecorded for exactly as
    /// long as the anomaly lasted. Two facts, two entries, each written
    /// when it becomes true.
    ///
    /// Emitted **once** per realm death: [`crate::lifecycle`] latches the
    /// transition, so the EOF and the `SIGCHLD` for one death produce one
    /// of these no matter which arrives first, or whether both do.
    /// The human's promote chord filled the core-held clipboard slot
    /// (WS-E.2.1, issue #213).
    ///
    /// **Length and digest only, and there is no field content could go in.**
    /// The secrecy contract this module inherits from [`crate::identity`] is
    /// structural here for the same reason [`ActuationDetail::Text`] is: a
    /// clipboard carries passwords, and a journal that recorded one would be a
    /// credential store built by accident. `mime` is this core's own
    /// [`crate::clipboard::CLIPBOARD_MIME`] constant, never the shim's bytes, so
    /// not even the type field can carry attacker-chosen text.
    ClipboardPromoted {
        /// The realm the bytes came from.
        realm: &'a RealmId,
        /// The one served type, from a constant.
        mime: &'static str,
        /// Length only -- **never** the bytes.
        bytes: usize,
        /// BLAKE3 over the UTF-8, tagged like every other digest here: enough
        /// to see that the same string crossed twice without the log holding
        /// it.
        digest: &'a blake3::Hash,
    },
    /// The human's offer chord handed the slot to a realm (WS-E.2.1).
    ///
    /// **Named `offered`, not `pasted`, and the distinction is the same one
    /// `shim/README.md` makes about `sent` versus `delivered`.** The core hands
    /// the bytes to the target realm's shim, which installs them as its app's
    /// ordinary selection; whether the human then pastes is invisible to the
    /// core, and an entry claiming a paste would be a record of something
    /// nothing here observed. Issue #213 asked for `ClipboardPasted`; this is
    /// that entry under an honest name.
    ClipboardOffered {
        /// The realm the slot was offered to.
        realm: &'a RealmId,
        /// The realm it was promoted from -- so one journal line answers "what
        /// crossed which boundary" without correlating two.
        source: &'a RealmId,
        mime: &'static str,
        /// Length only -- **never** the bytes.
        bytes: usize,
        digest: &'a blake3::Hash,
    },
    /// A clipboard gesture reached the core and moved nothing (WS-E.2.1).
    ///
    /// Written for every refusing outcome -- no realm bound, an empty slot, a
    /// shim with no selection, a type outside the allow-list, a selection past
    /// the cap -- because a human asking "why did my copy not work" has no
    /// other instrument: the core has no surface on which to tell them, which
    /// is a published cost of D-024 rather than something this entry fixes.
    ClipboardRefused {
        /// The realm the gesture was aimed at, or `null` when none was bound.
        realm: Option<&'a RealmId>,
        /// `promote` or `offer`, from
        /// [`crate::clipboard::ClipboardGesture::label`].
        gesture: &'static str,
        /// A fixed label from a closed vocabulary -- never free-form text.
        reason: &'static str,
    },
    /// The human's screenshot chord wrote a file (WS-E.2.4, issue #216).
    ///
    /// **It journals for the same reason a capture does, and the reason is
    /// B1.** The flight recorder identifies every observation made of a realm,
    /// unconditionally and never sampled. A human screenshot is an observation
    /// of the same realm that additionally leaves a file on disk that any
    /// same-uid app can read; leaving it out would make a replay show every
    /// agent capture and be silent about the human's, which is a hole in the
    /// one surface this project offers for auditing what was seen.
    ///
    /// It carries **no principal and no grant fields, in any configuration**,
    /// and that absence is the entry's point: a human is not a principal, and a
    /// screenshot passed no enforcement decision, so a field naming one would
    /// be a fiction a later reader would take for a fact.
    ScreenshotWritten {
        /// The realm whose view was written -- the one the human's input
        /// follows, which is the one they are looking at.
        realm: &'a RealmId,
        width: u32,
        height: u32,
        /// BLAKE3 over the **file's bytes**, not over the pixels. The entry has
        /// one job -- identify the artifact on disk -- and a digest of
        /// something else could not do it. It is therefore deliberately *not*
        /// comparable with a `use_decision`'s frame digest for the same frame;
        /// see [`crate::capture::render_screenshot`].
        digest: &'a ObservationDigest,
        /// The file's name **within** the configured directory: one path
        /// component, minted by the core from two integers
        /// ([`crate::screenshot::ScreenshotDir::write`]). The directory itself
        /// is not repeated per entry -- it is a session-wide constant the
        /// startup log states once.
        file: &'a str,
    },
    /// The human's screenshot chord produced no file (WS-E.2.4).
    ///
    /// Written for every refusing outcome -- no realm bound, no cached view,
    /// the encoder refusing a degenerate readback, a full or unwritable
    /// directory -- because a human asking "where did my screenshot go" has no
    /// other instrument: the core has no surface on which to tell them. The
    /// same argument, and the same shape, as
    /// [`Event::ClipboardRefused`].
    ScreenshotFailed {
        /// The realm the gesture was aimed at, or `null` when none was bound.
        realm: Option<&'a RealmId>,
        /// A fixed label from a closed vocabulary -- never free-form text and
        /// never an OS error string, which could carry bytes the core did not
        /// choose.
        reason: &'static str,
    },
    /// The session's physical input was taken away from every realm
    /// (WS-E.2.2, issue #214): a lock screen went up.
    ///
    /// A session-level fact with no principal and no realm, exactly like
    /// [`Event::DeadManTriggered`]: no wire message locks this session, and
    /// the only things that can are the human's own chord, the human's own
    /// absence, and — under a policy the human configured — the human's own
    /// departure to another VT.
    SessionLocked {
        /// `chord`, `idle` or `seat`, from [`crate::lock::LockCause::label`]
        /// -- a closed vocabulary, never free-form text. `seat` appears only
        /// under `--lock-on-seat-change immediate` (issue #246); a session that
        /// never names that flag can never produce it.
        cause: &'static str,
        /// Whether unlocking needs a passphrase. On the line because a journal
        /// reader deciding how much a `session_unlocked` entry is worth needs
        /// to know whether anything was proved; an unauthenticated privacy
        /// screen and a passphrase-backed lock produce the same entry shape and
        /// mean very different things.
        passphrase: bool,
        /// How many realms the session was holding when it locked.
        realms: usize,
    },
    /// One unlock attempt, accepted or refused (WS-E.2.2).
    ///
    /// **One entry per attempt, never a summary**, which is the whole reason
    /// this is a separate variant from [`Event::SessionUnlocked`]: a failed
    /// unlock is a security fact, and the *rate* is the signal. Three refusals
    /// a second apart and three a day apart are different sessions, and a
    /// summarised count cannot tell them apart. An accepted attempt is recorded
    /// too, so a session with one wrong guess before the right one is not
    /// reconstructible as one with none.
    ///
    /// Carries **nothing** about what was typed -- not the bytes, not a digest,
    /// and not the length. The secrecy contract [`Event::HandshakeBound`]
    /// applies to credentials is stricter here: a length is a real narrowing of
    /// an offline search, and there is no reconstruction question it answers.
    ///
    /// An emulated key carrying a passphrase character produces **no** entry at
    /// all -- it never reaches the gate's press arm
    /// ([`crate::lock::gate`]'s origin check), so an agent cannot even make the
    /// journal say it tried.
    UnlockAttempted { accepted: bool },
    /// The lock came down: the session's physical input reaches realms again
    /// (WS-E.2.2). Always preceded by an accepted [`Event::UnlockAttempted`].
    SessionUnlocked,
    /// The human chorded `Ctrl-Alt-F<n>` and the core asked the seat to switch
    /// (WS-E.3.5, D-031).
    ///
    /// Written **before** the call, so a request that never returns is still on
    /// record. That is not defensive style: the flight recorder for the run
    /// that produced this whole change contains 96 entries and **not one about
    /// the two chords the human pressed to get out of a session he could not
    /// leave**. The one artifact built to reconstruct a session afterwards was
    /// silent on the single most consequential thing that happened in it.
    ///
    /// A session-level fact with no principal and no realm, exactly like
    /// [`Event::SessionLocked`]: no wire message can move the human's VT, and
    /// the only thing that can is the human's own physical chord
    /// ([`crate::vt::VtRequest`] is unconstructible without one).
    VtSwitchRequested {
        /// The VT asked for: 1..=12, chosen by the core from the key pressed.
        vt: i32,
    },
    /// The seat refused the switch, or the core declined to ask (WS-E.3.5).
    VtSwitchRefused {
        vt: i32,
        /// A fixed label from a closed vocabulary -- `seat_refused`,
        /// `session_lost` or `already_here`. **Never an OS error string**, on
        /// [`Event::ClipboardRefused`]'s and [`Event::ScreenshotFailed`]'s
        /// rule: a journal field an errno *message* can reach is a journal
        /// field an attacker's filename can reach.
        reason: &'static str,
        /// `AsErrno::as_errno()`'s integer, or `null` for a failure that has
        /// none (a lost session). An integer is safe where the message is not.
        errno: Option<i32>,
    },
    /// The seat **accepted** the switch and no pause followed within the
    /// watchdog window (WS-E.3.5).
    ///
    /// `libseat_switch_session` is asynchronous: `Ok(())` means *accepted*, not
    /// *switched*. An `Ok` followed by nothing is exactly the shape of the
    /// defect this whole change exists for — a chord that appears to work and
    /// does not — so the two are distinguished in the journal rather than
    /// collapsed into one success entry.
    VtSwitchStalled {
        vt: i32,
        /// How long the core waited for the seat's `PauseSession`.
        after_ms: u64,
    },
    /// **The panel went dark on the idle timer** (issue #259):
    /// [`crate::backend::blank`]'s cover went up, and everything behind it kept
    /// running.
    ///
    /// A session-level fact with no principal and no realm, on
    /// [`Event::SessionLocked`]'s shape and by [`Event::VtSwitchRequested`]'s
    /// argument one rung over: the artifact built to reconstruct a session
    /// afterwards was silent about the panel going dark, and a dark panel is not
    /// a neutral fact here. **Idle blanks and does not lock** (D-033), so the
    /// blank itself never changes authority and every agent's grants stay live
    /// across it — which makes "was the human able to see what the agent was
    /// doing?" a question this journal could not previously answer at all.
    ///
    /// Written when the **cover** goes up rather than when the display power
    /// state is set, because the cover is the instant the human stops seeing
    /// their session, and because a `clear()` the display controller refuses
    /// still leaves them looking at black ([`crate::backend::drm`]'s
    /// `service_screen_power`).
    ScreenBlanked {
        /// How many grants were `Active` at that instant.
        ///
        /// **Bounds the dark window, never enumerates it.** A grant minted and
        /// revoked entirely between this entry and its [`Event::ScreenWoke`]
        /// appears in neither count; the grant lifecycle entries already in the
        /// journal are what reconstruct the inside of the window. Stated here so
        /// a reader does not take the pair for a census.
        live_grants: usize,
        /// **Whether a lock was up at this instant** — sampled from
        /// [`crate::lock::LockScreen::is_locked`], never assumed.
        ///
        /// D-033 says an idle blank does not *raise* a lock, and that is a
        /// statement about what the blank does, **not** about what it finds. The
        /// two configurations that reach a locked, blanked session are ordinary:
        /// a human chords the lock and then walks away past `--blank-idle`, and
        /// `--blank-idle 300 --lock-idle 600` puts the idle lock up behind a
        /// panel that has been dark since 300 s
        /// (`crate::lock::gate`'s `a_blank_does_not_disable_the_idle_lock` pins
        /// the second). A hardcoded `false` here would be the flight recorder
        /// asserting an unlocked dark window that was in fact locked, which is
        /// worse than the silence #259 replaced.
        locked: bool,
    },
    /// **The blank ended** (issue #259) — and the entry says *how*, because the
    /// three ways are not the same fact.
    ///
    /// Paired with exactly one preceding [`Event::ScreenBlanked`]; the two are
    /// edge-triggered from one state field, so neither can repeat while the
    /// other is owed.
    ScreenWoke {
        /// How long the cover was on the panel: the span the human could not
        /// see. Measured from the cover going up, not from the power-down.
        dark_ms: u64,
        /// A fixed label from a closed vocabulary — `flip_landed`, `no_flip` or
        /// `seat_lost` ([`crate::backend::blank::WakeOutcome::label`]).
        /// **Only `flip_landed` says the panel came back**: `no_flip` is the
        /// core giving up on a modeset it never saw complete, which is the
        /// failure `docs/book/src/recovery.md` calls indistinguishable from a
        /// wedge.
        outcome: &'static str,
        /// How many grants were `Active` when the blank ended.
        /// [`Event::ScreenBlanked::live_grants`]'s caveat applies unchanged.
        live_grants: usize,
        /// Whether a lock was up when the blank ended, sampled at this instant
        /// exactly as [`Event::ScreenBlanked::locked`] is.
        ///
        /// **Carried on both ends on purpose.** A lock can raise or lower while
        /// the panel is dark — the idle raise reads the same activity clock the
        /// blank does and is deliberately not suppressed by a dark screen — so
        /// one sample could not describe the window. Two samples bound it; the
        /// `session_locked` / `session_unlocked` entries between them are what
        /// reconstruct its inside, which is `live_grants`' rule applied to the
        /// other field.
        locked: bool,
    },
    /// **The human pressed a brightness key and the core acted on it**
    /// (D-041, issue #303).
    ///
    /// One entry per gated press, and that rate is a replacement rather than
    /// an addition: before D-041 the same press produced a
    /// [`Event::SeatDelivered`] line, because the key was delivered to the
    /// focused realm. It is consumed now, so this entry takes that one's place
    /// and the journal's volume on the brightness path is unchanged.
    ///
    /// **Journalled at all** because a *write* is not a read. `status::battery`
    /// states that its sysfs read is never journalled -- the reading goes to
    /// the strip's raster and nowhere else -- and this is the other case: an
    /// actuation on the human's own display, by the trusted core, on a second
    /// display-power interface the blank state machine knows nothing about.
    /// D-041 says the human's press is *"a fact the core acts on and
    /// journals"*, and `screen_blanked`/`screen_woke` are the precedent for
    /// recording a display-power change rather than inferring one.
    BacklightStepped {
        /// Which way the human asked, from
        /// [`crate::backlight::Step::label`] -- `up` or `down`.
        direction: &'static str,
        /// What happened, from the closed vocabulary
        /// [`crate::backlight::Outcome::label`] mints: `stepped`, `at_limit`,
        /// `not_configured`, `no_device`, `unreadable` or `not_writable`.
        /// Never an errno and never an OS string, for the reason
        /// [`Event::ClipboardRefused`]'s reason field gives.
        outcome: &'static str,
        /// The percentage of `max_brightness` that was written, or `null` when
        /// nothing was. **A percentage rather than the raw value**, because the
        /// raw ceiling varies by four orders of magnitude between panels and a
        /// journal reader has no way to know this machine's.
        percent: Option<u8>,
    },
    /// A shim's `push_tree` (P2.5.3) or `push_rows` (P2.5.7) the core
    /// refused: `invalid_tree`, the log-and-close condition of
    /// `vitrin_shim_surface`, so this realm's `realm_died` with
    /// `connection_fault` follows it. Since E2.5 the payload can be an app's
    /// own, relayed by its shim (docs/protocol/15-vitrin-semantic-v1.md), and
    /// a shim checks it first, so this entry is the journal's evidence of a
    /// shim that relayed what it should have refused, or forged one. It names
    /// the rule and never carries a byte of the payload.
    TreeRefused {
        realm: &'a RealmId,
        /// The IDL condition, from a closed vocabulary
        /// ([`crate::semantic::InvalidTree::label`]).
        rule: &'static str,
        /// For `malformed` the page's rule the reader refused it by, and for
        /// `not_the_rows` the one of `push_rows`
        /// ([`crate::semantic::InvalidTree::reader_rule`]); `null` otherwise.
        reader_rule: Option<&'static str>,
    },
    /// What the semantic trees this realm's shim connection latched came
    /// from (P2.5.5), by the producer the shim named for each with
    /// `vitrin_shim_surface.set_tree_source`: trees, and the nodes they held.
    /// Written once per realm, immediately before its `realm_died`, when the
    /// realm had a shim connection. Accounting only. It is how ★P2.5.5's gate
    /// proves that a native app's trees reached the served tree and the
    /// accessibility bridge's did not, and it says what the shim said: a
    /// shim can misname a producer as easily as it can forge a payload.
    TreeSources {
        realm: &'a RealmId,
        counts: crate::shim::TreeSourceCounts,
    },
    RealmDied {
        realm: &'a RealmId,
        /// The shim that was serving the realm. It may already be reaped.
        pid: u32,
        /// Which observation ended the realm, from a closed vocabulary
        /// ([`crate::lifecycle::DeathCause::label`]) -- never free-form
        /// `Display` text, per this log's convention.
        cause: &'static str,
    },
    /// A realm's shim process was reaped (P1.5.3): the bookkeeping half of
    /// the death above, carrying the classified exit status. Its presence
    /// is also the log's evidence that **no zombie was left behind** -- the
    /// core waited on this pid and collected it.
    RealmExited {
        realm: &'a RealmId,
        pid: u32,
        /// `exited`, `signaled`, or `unknown`
        /// ([`crate::lifecycle::ExitClass`]).
        disposition: &'static str,
        /// The exit code, for `exited`; `null` otherwise.
        code: Option<i32>,
        /// The terminating signal number, for `signaled`; `null` otherwise.
        /// A `kill -9` of a shim mid-frame lands here as 9.
        signal: Option<i32>,
        /// Whether the core sent that signal itself (the shutdown ladder)
        /// or merely observed it (a crash). The difference between "we
        /// terminated the realm" and "the realm died" is not recoverable
        /// from the signal number alone -- SIGKILL is both the ladder's
        /// last rung and the classic external `kill -9`.
        core_initiated: bool,
    },
    /// A principal connection closed: its pending petitions were withdrawn
    /// and its grants died with it.
    ConnectionTeardown {
        connection: ConnectionId,
        /// `None` when the connection never bound.
        identity: Option<&'a PrincipalIdentity>,
        withdrawn_petitions: usize,
        removed_grants: usize,
    },
}

impl Event<'_> {
    /// The `kind` label. Stable: a reader switches on this string.
    fn kind(&self) -> &'static str {
        match self {
            Event::RunStarted { .. } => "run_started",
            Event::RunEnded { .. } => "run_ended",
            Event::RecordingResumed { .. } => "recording_resumed",
            Event::HandshakeBound { .. } => "handshake_bound",
            Event::HandshakeRefused { .. } => "handshake_refused",
            Event::PetitionRequested { .. } => "petition_requested",
            Event::ConsentTransition { .. } => "consent_transition",
            Event::PetitionResolved { .. } => "petition_resolved",
            Event::PetitionUndelivered { .. } => "petition_undelivered",
            Event::UseDecision { .. } => "use_decision",
            Event::UseRefusalSummary { .. } => "use_refusal_summary",
            Event::UseRefusalOverflow { .. } => "use_refusal_overflow",
            Event::SeatDelivered { .. } => "seat_delivered",
            Event::DesignationSettled { .. } => "designation_settled",
            Event::EgressProxyAttached { .. } => "egress_proxy_attached",
            Event::ConnectSettled { .. } => "connect_settled",
            Event::RowsSettled { .. } => "rows_settled",
            Event::GrantSpent { .. } => "grant_spent",
            Event::GrantExpired { .. } => "grant_expired",
            Event::GrantRevoked { .. } => "grant_revoked",
            Event::DeadManTriggered { .. } => "dead_man_triggered",
            Event::AttentionPressed { .. } => "attention_pressed",
            Event::AttentionClaimed { .. } => "attention_claimed",
            Event::GrantRemoved { .. } => "grant_removed",
            Event::RealmSpawned { .. } => "realm_spawned",
            Event::RealmSpawnFailed { .. } => "realm_spawn_failed",
            Event::ClipboardPromoted { .. } => "clipboard_promoted",
            Event::ClipboardOffered { .. } => "clipboard_offered",
            Event::ClipboardRefused { .. } => "clipboard_refused",
            Event::ScreenshotWritten { .. } => "screenshot_written",
            Event::ScreenshotFailed { .. } => "screenshot_failed",
            Event::SessionLocked { .. } => "session_locked",
            Event::UnlockAttempted { .. } => "unlock_attempted",
            Event::SessionUnlocked => "session_unlocked",
            Event::VtSwitchRequested { .. } => "vt_switch_requested",
            Event::VtSwitchRefused { .. } => "vt_switch_refused",
            Event::VtSwitchStalled { .. } => "vt_switch_stalled",
            Event::ScreenBlanked { .. } => "screen_blanked",
            Event::ScreenWoke { .. } => "screen_woke",
            Event::BacklightStepped { .. } => "backlight_stepped",
            Event::TreeRefused { .. } => "tree_refused",
            Event::TreeSources { .. } => "tree_sources",
            Event::RealmDied { .. } => "realm_died",
            Event::RealmExited { .. } => "realm_exited",
            Event::ConnectionTeardown { .. } => "connection_teardown",
        }
    }

    /// Append this entry's kind-specific fields to the open envelope
    /// object. Every branch writes a fixed field set: absent information is
    /// an explicit `null`, never a missing key, so a reader never has to
    /// distinguish "this version could not say" from "the writer forgot".
    fn write_body(&self, out: &mut String) {
        match *self {
            Event::RunStarted {
                pid,
                core_version,
                consent_policy,
                isolation,
                isolation_floor,
                isolation_ceiling,
            } => {
                field_u64(out, "pid", u64::from(pid));
                field_str(out, "core_version", core_version);
                field_str(out, "consent_policy", consent_policy);
                // Fixed fields with build-varying string values, on the rule
                // this file already states: a reader must never have to tell
                // "this version could not say" from "the writer forgot", so
                // the keys are always present and the *values* carry what
                // this build and this machine happen to be.
                //
                // Three of them, because they answer three different
                // questions and collapsing any two would lose one:
                // `isolation` is what the operator selected, `isolation_floor`
                // is what this build requires, `isolation_ceiling` is what
                // this machine measured.
                field_str(out, "isolation", isolation);
                field_str(out, "isolation_floor", isolation_floor);
                field_str(out, "isolation_ceiling", isolation_ceiling);
                // Stated once per run so a reader knows the digest
                // vocabulary before it meets the first capture.
                field_str(out, "digest_alg", DIGEST_ALG);
            }
            Event::RunEnded { dropped_entries } => {
                field_u64(out, "dropped_entries", dropped_entries);
            }
            Event::RecordingResumed {
                dropped_entries,
                attempt,
            } => {
                field_u64(out, "dropped_entries", dropped_entries);
                field_u64(out, "attempt", u64::from(attempt));
                field_u64(out, "attempt_budget", u64::from(RECOVERY_ATTEMPTS));
            }
            Event::HandshakeBound {
                connection,
                peer,
                identity,
                credential_type,
                credential_bytes,
            } => {
                field_display(out, "connection", connection);
                write_peer(out, peer);
                field_str(out, "identity", identity.as_str());
                field_str(out, "credential_type", credential_type);
                field_u64(out, "credential_bytes", credential_bytes as u64);
            }
            Event::HandshakeRefused {
                connection,
                peer,
                cause_class,
                claimed_identity,
                credential_type,
                credential_bytes,
            } => {
                field_display(out, "connection", connection);
                write_peer(out, peer);
                field_str(out, "cause_class", cause_class);
                // The verifier bound no identity, so there is none to
                // state; the claimed string beside it is the client's.
                field_null(out, "identity");
                field_str(out, "claimed_identity", claimed_identity);
                field_str(out, "credential_type", credential_type);
                field_u64(out, "credential_bytes", credential_bytes as u64);
            }
            Event::PetitionRequested {
                connection,
                identity,
                realm_name,
                grant_wire_id,
                consent_wire_id,
                resource,
                endpoints,
                requested,
            } => {
                field_display(out, "connection", connection);
                field_str(out, "identity", identity.as_str());
                field_str(out, "realm_name", realm_name);
                field_u64(out, "grant_wire_id", u64::from(grant_wire_id));
                field_u64(out, "consent_wire_id", u64::from(consent_wire_id));
                field_str(out, "resource", resource);
                write_endpoints(out, endpoints);
                open_object(out, "requested");
                write_verbs(out, requested.verbs);
                field_str(
                    out,
                    "persistence",
                    wire_persistence_label(requested.persistence),
                );
                field_u64(out, "expiry_ms", u64::from(requested.expiry_ms));
                field_u64(out, "max_event_rate", u64::from(requested.max_event_rate));
                field_u64(out, "flags", u64::from(requested.flags));
                close_object(out);
            }
            Event::ConsentTransition {
                connection,
                consent_wire_id,
                state,
                petition,
            } => {
                field_display(out, "connection", connection);
                field_u64(out, "consent_wire_id", u64::from(consent_wire_id));
                field_str(out, "state", consent_state_label(state));
                match petition {
                    Some(id) => field_display(out, "petition", id),
                    None => field_null(out, "petition"),
                }
            }
            Event::PetitionResolved {
                connection,
                grant_wire_id,
                outcome,
                effective,
                grant_id,
                issuer,
                pinned,
            } => {
                field_display(out, "connection", connection);
                field_u64(out, "grant_wire_id", u64::from(grant_wire_id));
                field_str(out, "outcome", outcome_label(outcome));
                if let Some(pinned) = pinned {
                    open_object(out, "pinned_addrs");
                    for (host, addresses) in pinned.iter() {
                        field_addresses(out, host, addresses.addresses());
                    }
                    close_object(out);
                }
                match grant_id {
                    Some(id) => field_display(out, "grant_id", id),
                    None => field_null(out, "grant_id"),
                }
                match issuer {
                    Some(i) => field_str(out, "issuer", issuer_label(i)),
                    None => field_null(out, "issuer"),
                }
                write_effective(out, effective);
            }
            Event::PetitionUndelivered {
                connection,
                grant_wire_id,
                outcome,
                effective,
                issuer,
                reason,
            } => {
                field_display(out, "connection", connection);
                field_u64(out, "grant_wire_id", u64::from(grant_wire_id));
                field_str(out, "outcome", outcome_label(outcome));
                field_str(out, "reason", reason);
                // No row was minted (except on `transport`, where the
                // `petition_resolved` beside this line names it), so there
                // is nothing to name here.
                field_null(out, "grant_id");
                match issuer {
                    Some(i) => field_str(out, "issuer", issuer_label(i)),
                    None => field_null(out, "issuer"),
                }
                write_effective(out, effective);
            }
            Event::UseDecision {
                connection,
                facet_wire_id,
                grant_wire_id,
                verb,
                grant_row,
                detail,
                connect,
                outcome,
            } => {
                field_display(out, "connection", connection);
                field_u64(out, "facet_wire_id", u64::from(facet_wire_id));
                field_u64(out, "grant_wire_id", u64::from(grant_wire_id));
                field_str(out, "verb", verb_label(verb));
                match *outcome {
                    UseOutcome::Admitted {
                        grant, frame, tree, ..
                    } => {
                        field_str(out, "decision", "allowed");
                        // The admitting row itself -- authoritative, and by
                        // construction the same row `grant_row` names.
                        field_display(out, "grant_id", grant);
                        field_null(out, "refusal");
                        field_null(out, "refusal_voiced");
                        write_frame(out, frame);
                        write_tree(out, tree);
                    }
                    // **`owed`, never `allowed`** (issue #343). The authority
                    // chain said yes and the rung is spent, so this is an
                    // admission -- but nothing has been delivered, and a line
                    // that said `allowed` for a descriptor no client has
                    // received would be exactly the gap between a journal and
                    // the world this log exists to close. A reader can tell
                    // the two apart on the decision field alone, and can join
                    // this line to its outcome on `designation_id`.
                    UseOutcome::Owed {
                        grant,
                        designation,
                        expires_in_ms,
                        ..
                    } => {
                        field_str(out, "decision", "owed");
                        field_display(out, "grant_id", grant);
                        field_display(out, "designation_id", designation);
                        field_u64(out, "expires_in_ms", u64::from(expires_in_ms));
                        field_null(out, "refusal");
                        field_null(out, "refusal_voiced");
                        // No frame: an admission whose terminal is owed has
                        // delivered no observation to identify.
                        write_frame(out, None);
                        write_tree(out, None);
                    }
                    // `owed` for the reason above (P2.7.3): admitted, and
                    // no connection handed over yet.
                    UseOutcome::Connecting { grant, connect, .. } => {
                        field_str(out, "decision", "owed");
                        field_display(out, "grant_id", grant);
                        field_display(out, "connect_id", connect);
                        field_null(out, "refusal");
                        field_null(out, "refusal_voiced");
                        write_frame(out, None);
                        write_tree(out, None);
                    }
                    // `owed` too (P2.5.7): the app has not answered, and
                    // nothing was observed.
                    UseOutcome::Asking { grant, rows, .. } => {
                        field_str(out, "decision", "owed");
                        field_display(out, "grant_id", grant);
                        field_display(out, "rows_id", rows);
                        field_null(out, "refusal");
                        field_null(out, "refusal_voiced");
                        write_frame(out, None);
                        write_tree(out, None);
                    }
                    // **`fatal`** (P2.2.4): admitted, then the request
                    // proved to name something no correct client sends, and
                    // the connection closes. Nothing was delivered.
                    UseOutcome::Fatal {
                        grant, violation, ..
                    } => {
                        field_str(out, "decision", "fatal");
                        field_display(out, "grant_id", grant);
                        field_null(out, "refusal");
                        field_null(out, "refusal_voiced");
                        match violation {
                            crate::enforcement::UseViolation::TreeVersionAhead {
                                since_version,
                            } => {
                                field_str(out, "violation", "tree_version_ahead");
                                field_u64(out, "since_version", u64::from(since_version));
                            }
                            crate::enforcement::UseViolation::EpochAhead { expected_epoch } => {
                                field_str(out, "violation", "epoch_ahead");
                                field_u64(out, "expected_epoch", u64::from(expected_epoch));
                            }
                        }
                        write_frame(out, None);
                        write_tree(out, None);
                    }
                    // Never recorded: the caller journals the decision it
                    // leads to ([`crate::principal`]).
                    UseOutcome::Resolving { .. } => {}
                    // **`stale`** (P2.3.2): authorized, judged stale by the
                    // compare-and-swap, not performed, answered
                    // `vitrin_grant.stale` (never coalesced, so always
                    // voiced). The node and the expected epoch are in the
                    // `epoch` object below; the view's epoch it was judged
                    // at is here, so a replay can re-check the decision.
                    // So are the answer's settle estimate (P2.3.4) and why
                    // it was stale, with the view's invalidation counters
                    // at that moment (P2.3.7), neither of which is on the
                    // wire.
                    UseOutcome::Stale {
                        grant,
                        current_epoch,
                        retry_after_epoch,
                        cause,
                        counts,
                        ..
                    } => {
                        field_str(out, "decision", "stale");
                        field_display(out, "grant_id", grant);
                        field_null(out, "refusal");
                        field_null(out, "refusal_voiced");
                        field_u64(out, "current_epoch", u64::from(current_epoch));
                        field_u64(out, "retry_after_epoch", u64::from(retry_after_epoch));
                        write_cause(out, cause);
                        write_invalidations(out, counts);
                        write_frame(out, None);
                        write_tree(out, None);
                    }
                    UseOutcome::Refused {
                        code,
                        voiced,
                        reach,
                    } => {
                        field_str(out, "decision", "refused");
                        // The row the use was judged against, when one
                        // exists: a rate-limited, revoked, or expired use
                        // has a row and must name it. `null` only for a
                        // facet whose grant never resolved `granted`, which
                        // has no row -- the `not_granted` case.
                        match grant_row {
                            Some(id) => field_display(out, "grant_id", id),
                            None => field_null(out, "grant_id"),
                        }
                        field_str(out, "refusal", refusal_label(code));
                        // Whether the event actually reached the wire, or
                        // was coalesced away under the delivery
                        // classification's MAY-bounds.
                        field_bool(out, "refusal_voiced", voiced);
                        write_reach(out, reach);
                        write_frame(out, None);
                        write_tree(out, None);
                    }
                }
                // What was actuated (or `null` for a capture, whose
                // `frame` above answers the same question).
                write_input(out, detail);
                write_epoch_reference(out, detail);
                write_connect(out, connect);
            }
            Event::UseRefusalSummary {
                connection,
                grant_wire_id,
                grant_row,
                verb,
                ref connect,
                answer,
                repeats,
                total,
            } => {
                field_display(out, "connection", connection);
                field_u64(out, "grant_wire_id", u64::from(grant_wire_id));
                match grant_row {
                    Some(id) => field_display(out, "grant_id", id),
                    None => field_null(out, "grant_id"),
                }
                field_str(out, "verb", verb_label(verb));
                match answer {
                    RunAnswer::Denied(code, reach) => {
                        field_str(out, "decision", "refused");
                        field_str(out, "refusal", refusal_label(code));
                        write_reach(out, reach);
                    }
                    // The same members, in the same places, as the entry
                    // that opened the run.
                    RunAnswer::Stale {
                        node,
                        expected_epoch,
                        current_epoch,
                        cause,
                    } => {
                        field_str(out, "decision", "stale");
                        field_null(out, "refusal");
                        field_u64(out, "current_epoch", u64::from(current_epoch));
                        write_cause(out, cause);
                        open_object(out, "epoch");
                        field_null(out, "observed");
                        field_u64(out, "expected", u64::from(expected_epoch));
                        field_u64(out, "target", u64::from(node));
                        close_object(out);
                    }
                }
                write_connect(out, connect.as_ref());
                field_u64(out, "repeats", repeats);
                field_u64(out, "total_in_run", total);
            }
            Event::UseRefusalOverflow {
                connection,
                ref realm,
                repeats,
                total,
            } => {
                field_display(out, "connection", connection);
                if let Some(realm) = realm {
                    field_display(out, "realm", realm);
                }
                field_u64(out, "repeats", repeats);
                field_u64(out, "total", total);
            }
            Event::SeatDelivered {
                realm,
                event,
                origin,
            } => {
                field_display(out, "realm", realm);
                field_str(out, "event", event);
                field_str(out, "origin", origin);
            }
            Event::EgressProxyAttached { connection } => {
                field_display(out, "connection", connection);
            }
            Event::ConnectSettled {
                connection,
                connect,
                grant_id,
                outcome,
            } => {
                field_display(out, "connection", connection);
                field_display(out, "connect_id", connect);
                field_display(out, "grant_id", grant_id);
                field_str(out, "outcome", outcome);
            }
            Event::RowsSettled {
                connection,
                rows,
                grant_id,
                outcome,
                delivered,
            } => {
                field_display(out, "connection", connection);
                field_display(out, "rows_id", rows);
                field_display(out, "grant_id", grant_id);
                field_str(out, "outcome", outcome);
                match delivered {
                    Some((rows, _)) => field_u64(out, "rows", u64::from(rows)),
                    None => field_null(out, "rows"),
                }
                write_tree(out, delivered.map(|(_, tree)| tree));
            }
            Event::DesignationSettled {
                connection,
                designation,
                principal,
                realm,
                grant_id,
                target,
                mode,
                dev_ino,
                delivered,
                outcome,
            } => {
                field_display(out, "connection", connection);
                field_display(out, "designation", designation);
                field_display(out, "principal", principal);
                field_display(out, "realm", realm);
                field_display(out, "grant_id", grant_id);
                field_str(out, "target", target);
                field_str(out, "mode", mode);
                // Written as two fields rather than one pair so a reader can
                // grep either half; absent entirely when nothing was opened,
                // because a zero would read as an inode.
                if let Some((dev, ino)) = dev_ino {
                    field_u64(out, "st_dev", dev);
                    field_u64(out, "st_ino", ino);
                }
                field_bool(out, "delivered", delivered);
                field_str(out, "outcome", outcome);
            }
            Event::GrantSpent {
                connection,
                grant_id,
            } => {
                field_display(out, "connection", connection);
                field_display(out, "grant_id", grant_id);
                field_str(out, "transition", "active_to_spent");
            }
            Event::GrantExpired { grant_id } => {
                field_display(out, "grant_id", grant_id);
                field_str(out, "transition", "active_to_expired");
                field_str(out, "source", "proactive_sweep");
            }
            Event::GrantRevoked {
                grant_id,
                transition,
                scope,
                cause,
            } => {
                field_display(out, "grant_id", grant_id);
                field_str(out, "transition", transition);
                field_str(out, "scope", scope);
                field_str(out, "cause", cause);
            }
            Event::DeadManTriggered {
                chord,
                held_ms,
                revoked_grants,
                denied_petitions,
            } => {
                field_str(out, "chord", chord);
                field_u64(out, "held_ms", held_ms);
                field_u64(out, "revoked_grants", revoked_grants as u64);
                field_u64(out, "denied_petitions", denied_petitions as u64);
            }
            Event::AttentionPressed {
                chord,
                opened,
                notified,
            } => {
                field_str(out, "chord", chord);
                field_bool(out, "opened", opened);
                field_u64(out, "notified", notified as u64);
            }
            Event::AttentionClaimed {
                connection,
                principal,
                grant_id,
                verb,
            } => {
                field_display(out, "connection", connection);
                field_str(out, "principal", principal.as_str());
                field_display(out, "grant_id", grant_id);
                field_str(out, "verb", verb_label(verb));
            }
            Event::GrantRemoved {
                connection,
                grant_id,
            } => {
                field_display(out, "connection", connection);
                field_display(out, "grant_id", grant_id);
                // Removal, not revocation: the row is deleted, not marked
                // dead (the grant table's documented teardown contract).
                field_str(out, "transition", "active_to_removed");
                field_str(out, "source", "connection_teardown");
            }
            Event::RealmSpawned {
                realm,
                pid,
                origin,
                command,
                runtime_dir,
                env_allow,
                isolation,
            } => {
                field_display(out, "realm", realm);
                field_u64(out, "pid", u64::from(pid));
                // **Who asked.** Three fields, always written -- an
                // explicit `null` rather than an absent key, so a reader
                // never has to tell "this core could not say" from "the
                // writer forgot" (this method's rule).
                write_spawn_origin(out, origin);
                field_display(out, "command", command.display());
                field_display(out, "runtime_dir", runtime_dir.display());
                // Names only -- see the variant's docs. The core's two
                // injections are stated as facts of the model rather than
                // as data, because they are not configurable: the child's
                // WAYLAND_DISPLAY is always its own shim's socket inside
                // `runtime_dir`, and its XDG_RUNTIME_DIR is always
                // `runtime_dir` itself.
                write_string_array(out, "env_allow", env_allow);
                field_bool(out, "env_cleared", true);
                write_isolation(out, isolation);
            }
            Event::RealmSpawnFailed {
                realm,
                origin,
                command,
                cause_class,
            } => {
                field_display(out, "realm", realm);
                write_spawn_origin(out, origin);
                field_display(out, "command", command.display());
                field_str(out, "cause_class", cause_class);
                field_null(out, "pid");
            }
            Event::ClipboardPromoted {
                realm,
                mime,
                bytes,
                digest,
            } => {
                field_display(out, "realm", realm);
                field_str(out, "mime", mime);
                // Shape and identity only -- there is deliberately no `text`
                // member, in any configuration.
                field_u64(out, "bytes", bytes as u64);
                field_str(out, "digest_alg", DIGEST_ALG);
                field_str(out, "digest", &digest.to_hex());
            }
            Event::ClipboardOffered {
                realm,
                source,
                mime,
                bytes,
                digest,
            } => {
                field_display(out, "realm", realm);
                field_display(out, "source", source);
                field_str(out, "mime", mime);
                field_u64(out, "bytes", bytes as u64);
                field_str(out, "digest_alg", DIGEST_ALG);
                field_str(out, "digest", &digest.to_hex());
            }
            Event::ClipboardRefused {
                realm,
                gesture,
                reason,
            } => {
                match realm {
                    Some(realm) => field_display(out, "realm", realm),
                    None => field_null(out, "realm"),
                }
                field_str(out, "gesture", gesture);
                field_str(out, "reason", reason);
            }
            Event::ScreenshotWritten {
                realm,
                width,
                height,
                digest,
                file,
            } => {
                field_display(out, "realm", realm);
                field_u64(out, "width", u64::from(width));
                field_u64(out, "height", u64::from(height));
                field_str(out, "digest_alg", DIGEST_ALG);
                field_str(out, "digest", &digest.to_hex());
                field_str(out, "file", file);
            }
            Event::ScreenshotFailed { realm, reason } => {
                match realm {
                    Some(realm) => field_display(out, "realm", realm),
                    None => field_null(out, "realm"),
                }
                field_str(out, "reason", reason);
            }
            Event::SessionLocked {
                cause,
                passphrase,
                realms,
            } => {
                field_str(out, "cause", cause);
                field_bool(out, "passphrase", passphrase);
                field_u64(out, "realms", realms as u64);
            }
            Event::UnlockAttempted { accepted } => {
                field_bool(out, "accepted", accepted);
            }
            // No body: the entry IS the fact. Deliberately carrying nothing
            // about the attempt that succeeded (see the variant's docs).
            Event::SessionUnlocked => {}
            Event::VtSwitchRequested { vt } => {
                field_i64(out, "vt", i64::from(vt));
            }
            Event::VtSwitchRefused { vt, reason, errno } => {
                field_i64(out, "vt", i64::from(vt));
                field_str(out, "reason", reason);
                match errno {
                    Some(errno) => field_i64(out, "errno", i64::from(errno)),
                    None => field_null(out, "errno"),
                }
            }
            Event::VtSwitchStalled { vt, after_ms } => {
                field_i64(out, "vt", i64::from(vt));
                field_u64(out, "after_ms", after_ms);
            }
            Event::ScreenBlanked {
                live_grants,
                locked,
            } => {
                field_u64(out, "live_grants", live_grants as u64);
                // Stated on the entry rather than left to a reader who knows
                // D-033, because the absence of a `session_locked` line nearby
                // is not evidence: the lock may have gone up minutes earlier.
                // **Sampled, never assumed.** This was written as the literal
                // `false` and that was a false claim on two ordinary
                // configurations -- a chorded lock followed by a walk away, and
                // `--blank-idle 300 --lock-idle 600`, where the idle lock raises
                // behind a panel that has been dark since 300 s.
                field_bool(out, "locked", locked);
            }
            Event::ScreenWoke {
                dark_ms,
                outcome,
                live_grants,
                locked,
            } => {
                field_u64(out, "dark_ms", dark_ms);
                field_str(out, "outcome", outcome);
                field_u64(out, "live_grants", live_grants as u64);
                // The other end of the pair: one sample cannot describe a window
                // a lock can raise or lower inside.
                field_bool(out, "locked", locked);
            }
            Event::BacklightStepped {
                direction,
                outcome,
                percent,
            } => {
                field_str(out, "direction", direction);
                field_str(out, "outcome", outcome);
                // An explicit `null` rather than a missing key, on this
                // emitter's rule: absent information is said, never omitted.
                match percent {
                    Some(percent) => field_u64(out, "percent", u64::from(percent)),
                    None => field_null(out, "percent"),
                }
            }
            Event::TreeRefused {
                realm,
                rule,
                reader_rule,
            } => {
                field_display(out, "realm", realm);
                field_str(out, "rule", rule);
                match reader_rule {
                    Some(reader_rule) => field_str(out, "reader_rule", reader_rule),
                    None => field_null(out, "reader_rule"),
                }
            }
            Event::TreeSources { realm, counts } => {
                field_display(out, "realm", realm);
                field_u64(out, "bridge_trees", counts.bridge_trees);
                field_u64(out, "bridge_nodes", counts.bridge_nodes);
                field_u64(out, "native_trees", counts.native_trees);
                field_u64(out, "native_nodes", counts.native_nodes);
                field_u64(out, "unstated_trees", counts.unstated_trees);
                field_u64(out, "unstated_nodes", counts.unstated_nodes);
            }
            Event::RealmDied { realm, pid, cause } => {
                field_display(out, "realm", realm);
                field_u64(out, "pid", u64::from(pid));
                field_str(out, "cause", cause);
                // Stated as a fact of this build rather than left for a
                // reader to infer from the absence of a later spawn: the
                // MVP has no restart policy, so this death is terminal and
                // the realm stops admitting petitions here.
                field_bool(out, "restarting", false);
            }
            Event::RealmExited {
                realm,
                pid,
                disposition,
                code,
                signal,
                core_initiated,
            } => {
                field_display(out, "realm", realm);
                field_u64(out, "pid", u64::from(pid));
                field_str(out, "disposition", disposition);
                match code {
                    Some(code) => field_i64(out, "code", i64::from(code)),
                    None => field_null(out, "code"),
                }
                match signal {
                    Some(signal) => field_i64(out, "signal", i64::from(signal)),
                    None => field_null(out, "signal"),
                }
                field_bool(out, "core_initiated", core_initiated);
            }
            Event::ConnectionTeardown {
                connection,
                identity,
                withdrawn_petitions,
                removed_grants,
            } => {
                field_display(out, "connection", connection);
                match identity {
                    Some(id) => field_str(out, "identity", id.as_str()),
                    None => field_null(out, "identity"),
                }
                field_u64(out, "withdrawn_petitions", withdrawn_petitions as u64);
                field_u64(out, "removed_grants", removed_grants as u64);
            }
        }
    }
}

/// The `frame` member of a `use_decision`: the delivered observation's
/// identity (B1), or an explicit `null` when nothing was delivered.
fn write_frame(out: &mut String, frame: Option<ObservedFrame>) {
    match frame {
        Some(f) => {
            open_object(out, "frame");
            field_u64(out, "width", u64::from(f.width));
            field_u64(out, "height", u64::from(f.height));
            field_u64(out, "stride", u64::from(f.stride));
            field_str(out, "format", FRAME_FORMAT);
            field_u64(out, "bytes", f.bytes);
            field_str(out, "digest_alg", DIGEST_ALG);
            field_str(out, "digest", &f.digest.to_hex());
            close_object(out);
        }
        None => field_null(out, "frame"),
    }
}

/// The `tree` member of a `use_decision` (P2.1.6): the delivered tree's
/// identity (B1), or an explicit `null` when no tree was delivered. On every
/// `use_decision`, like `frame`, so a reader never branches on the verb to
/// find it.
fn write_tree(out: &mut String, tree: Option<ObservedTree>) {
    match tree {
        Some(t) => {
            open_object(out, "tree");
            field_str(out, "format", TREE_FORMAT);
            field_u64(out, "bytes", t.bytes);
            field_u64(out, "version", u64::from(t.version));
            match t.base_version {
                Some(base) => field_u64(out, "base_version", u64::from(base)),
                None => field_null(out, "base_version"),
            }
            field_str(out, "digest_alg", DIGEST_ALG);
            field_str(out, "digest", &t.digest.to_hex());
            close_object(out);
        }
        None => field_null(out, "tree"),
    }
}

/// The `effective` member: the authority a granted decision states (or
/// would have stated, for one that never reached its connection). Shared
/// by `petition_resolved` and `petition_undelivered` so the two render
/// identically -- a reader parses one shape.
fn write_effective(out: &mut String, effective: Option<EffectiveAuthority>) {
    match effective {
        Some(e) => {
            open_object(out, "effective");
            write_verbs(out, e.verbs);
            field_str(out, "persistence", rung_label(e.persistence));
            field_u64(out, "expiry_ms", u64::from(e.expiry_ms));
            field_u64(out, "max_event_rate", u64::from(e.max_event_rate.get()));
            close_object(out);
        }
        None => field_null(out, "effective"),
    }
}

/// The endpoints an `egress` petition names, each as `host:port`, or an
/// explicit null.
fn write_endpoints(out: &mut String, endpoints: &[NetSelector]) {
    if endpoints.is_empty() {
        return field_null(out, "endpoints");
    }
    key(out, "endpoints");
    out.push('[');
    for (i, endpoint) in endpoints.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_string(out, &endpoint.host_port());
    }
    out.push(']');
}

/// **Who made the core fork**, as three always-present fields (WS-E.1.1).
///
/// One writer for both spawn entries, so a reader parses one shape and the
/// success and failure lines cannot drift into disagreeing about what
/// `principal` means. Absent information is an explicit `null`, per
/// [`Event::write_body`]'s rule: a startup spawn genuinely has no principal
/// and no grant, and saying so is different from omitting the keys.
fn write_spawn_origin(out: &mut String, origin: SpawnOrigin<'_>) {
    match origin {
        SpawnOrigin::Startup => {
            field_str(out, "spawned_by", "startup");
            field_null(out, "principal");
            field_null(out, "grant_id");
        }
        SpawnOrigin::Launch { principal, grant } => {
            field_str(out, "spawned_by", "realm_launch");
            field_str(out, "principal", principal.as_str());
            field_display(out, "grant_id", grant);
        }
    }
}

/// The epoch-ready reference block (B1), null-versioned in v0. See the
/// module docs for each member's Phase-2/3 semantics; the shape is fixed
/// now so E3.4 replay can be written against it.
fn write_epoch_reference(out: &mut String, detail: Option<ActuationDetail>) {
    open_object(out, "epoch");
    field_null(out, "observed");
    // P2.3.2 fills `expected` and `target` for the node-addressed
    // actuations, the first uses that carry either; every other use still
    // cannot state them, and they stay null there.
    match detail {
        Some(
            ActuationDetail::ClickNode {
                node,
                expected_epoch,
            }
            | ActuationDetail::RevealNode {
                node,
                expected_epoch,
            }
            | ActuationDetail::TypeInto {
                node,
                expected_epoch,
                ..
            },
        ) => {
            field_u64(out, "expected", u64::from(expected_epoch));
            field_u64(out, "target", u64::from(node));
        }
        // It names a node of the view's tree and holds nobody to an epoch.
        Some(ActuationDetail::RequestRows(range)) => {
            field_null(out, "expected");
            field_u64(out, "target", u64::from(range.node));
        }
        _ => {
            field_null(out, "expected");
            field_null(out, "target");
        }
    }
    close_object(out);
}

/// `cause` -- why a `stale` use was stale (P2.3.7's attribution): the
/// labels of [`Moved`](crate::semantic::Moved), in its order. PRD Doc 2 §7's
/// classes that set the node's own epoch past the expected one
/// (`geometry`, `role`, `enabled_visible`, `text`, `reparent`) and
/// `naming` (`semantic/naming.rs`), or
/// `inserted` when that epoch is the node's insertion under a fresh id;
/// `layout` when the view's geometry or stacking changed after it;
/// `in_transition`; `gone` when no stored tree holds the node; `no_point`
/// for a click whose node has no point in the view; `not_focused` for a
/// `type_into` whose node is not the one focused node. Diagnostic: the
/// compare-and-swap never decides on it.
fn write_cause(out: &mut String, cause: crate::semantic::Moved) {
    key(out, "cause");
    out.push('[');
    for (i, label) in cause.labels().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_string(out, label);
    }
    out.push(']');
}

/// `invalidations` -- the view's per-node invalidation counters (P2.3.1's
/// instrumentation) at the moment of a `stale` decision, cumulative over
/// the view's life, so the difference between two entries is the work
/// between them.
fn write_invalidations(out: &mut String, c: crate::semantic::InvalidationCounts) {
    open_object(out, "invalidations");
    for (k, v) in [
        ("geometry", c.geometry),
        ("role", c.role),
        ("enabled_visible", c.enabled_visible),
        ("text", c.text),
        ("reparent", c.reparent),
        ("naming", c.naming),
        ("unlisted", c.unlisted),
        ("kept", c.kept),
        ("inserted", c.inserted),
        ("removed", c.removed),
        ("layout", c.layout),
        ("transitions", c.transitions),
        ("settled", c.settled),
    ] {
        field_u64(out, k, v);
    }
    close_object(out);
}

/// `peer_uid` / `peer_pid` -- the kernel-attested credentials the transport
/// recorded at accept. The pid is `null` when not mappable into the core's
/// pid namespace, and is diagnostic only: uid is the authority anchor.
fn write_peer(out: &mut String, peer: PeerCred) {
    field_u64(out, "peer_uid", u64::from(peer.uid));
    match peer.pid {
        Some(pid) => field_i64(out, "peer_pid", i64::from(pid)),
        None => field_null(out, "peer_pid"),
    }
}

/// `verbs` (names, for humans) plus `verbs_bits` (the exact bitmask, for
/// machines): a reader never has to infer one from the other, and an
/// unknown future bit is still visible in `verbs_bits`.
///
/// Every verb the IDL defines is named here, including the ones this core
/// refuses `unsupported` at admission (D-017/D-018) -- a
/// journal entry for a refused petition must say *what was asked for*, and "a
/// defined verb rendered as no name at all" is exactly the audit gap this pair
/// of fields exists to close. Appending a verb to the IDL means appending it
/// here in the same change; the unserved-set catalogue test in
/// [`crate::consent::render`] is what notices a new bit at all, and
/// `every_verb_bit_has_a_journal_label` is what refuses to let it land here
/// unnamed -- it did exactly that for `egress` (128) at P2.7.2, which is a
/// refused-petition verb and therefore precisely the case this pair of
/// fields exists for.
fn write_verbs(out: &mut String, verbs: Verb) {
    key(out, "verbs");
    out.push('[');
    let mut named = 0u32;
    for (bit, name) in [
        (Verb::OBSERVE, "observe"),
        (Verb::ACTUATE_POINTER, "actuate_pointer"),
        (Verb::ACTUATE_TEXT, "actuate_text"),
        (Verb::OBSERVE_CURSOR, "observe_cursor"),
        (Verb::LAYOUT_ARRANGE, "layout_arrange"),
        (Verb::LAYOUT_FOCUS, "layout_focus"),
        (Verb::REALM_LAUNCH, "realm_launch"),
        (Verb::EGRESS, "egress"),
    ] {
        if verbs.contains(bit) {
            if named > 0 {
                out.push(',');
            }
            push_json_string(out, name);
            named += 1;
        }
    }
    out.push(']');
    field_u64(out, "verbs_bits", u64::from(verbs.bits()));
}

/// A JSON array of strings, each escaped like any other string value.
fn write_string_array(out: &mut String, k: &str, values: &[String]) {
    key(out, k);
    out.push('[');
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_string(out, value);
    }
    out.push(']');
}

// ---------------------------------------------------------------------------
// Stable enum labels
// ---------------------------------------------------------------------------

/// The single verb a facet use exercises. Falls back to `unknown` rather
/// than panicking or lying if a future multi-bit value ever reaches here;
/// `verbs_bits` on petition entries always carries the exact mask.
/// The IDL's own spelling of a single verb bit, for the journal.
///
/// **Every bit in [`Verb::VALID_MASK`] is named**, and that is a correction
/// rather than a completion: this covered exactly the three version-1 verbs, so
/// `layout_focus`, `layout_arrange`, `realm_launch` and `observe_cursor` all
/// rendered as `"unknown"` — a `use_decision` line that could not say which
/// verb was decided. It was found by WS-E.1.7, whose own journal assertions are
/// about the two layout verbs; `every_verb_bit_has_a_journal_label` keeps the
/// next appended bit from re-opening it silently.
///
/// It did exactly that for `designate_file` (P2.6.5): the bit landed in the
/// IDL and this table went red on the same run. The label was added here
/// while **no deployment yet served the verb** (the reference core has since
/// P2.6.6) — an admission refusal is journaled with the verb the petition
/// named, so a bit can reach this function long before any chokepoint arm
/// exists for it.
///
/// `"unknown"` survives for a value that is not a single defined bit (a mask, or
/// zero), which the chokepoint cannot produce — one facet, one verb — but which
/// this function must still be total for.
fn verb_label(verb: Verb) -> &'static str {
    match verb {
        Verb::OBSERVE => "observe",
        Verb::ACTUATE_POINTER => "actuate_pointer",
        Verb::ACTUATE_TEXT => "actuate_text",
        Verb::OBSERVE_CURSOR => "observe_cursor",
        Verb::LAYOUT_ARRANGE => "layout_arrange",
        Verb::LAYOUT_FOCUS => "layout_focus",
        Verb::DESIGNATE_FILE => "designate_file",
        Verb::REALM_LAUNCH => "realm_launch",
        Verb::EGRESS => "egress",
        _ => "unknown",
    }
}

/// The scroll axis of an `actuate_pointer` scroll.
fn axis_label(axis: Axis) -> &'static str {
    match axis {
        Axis::Vertical => "vertical",
        Axis::Horizontal => "horizontal",
    }
}

fn refusal_label(code: Refusal) -> &'static str {
    match code {
        Refusal::NotGranted => "not_granted",
        Refusal::Expired => "expired",
        Refusal::Revoked => "revoked",
        Refusal::RateLimited => "rate_limited",
        Refusal::Preempted => "preempted",
        Refusal::ConsentHeld => "consent_held",
        Refusal::NoSurface => "no_surface",
        Refusal::Internal => "internal",
        // Emitted only through `realm_launch`, which this core has served
        // since WS-E.1.1: a launch past `MAX_REALMS` refuses `capacity` in
        // `session.rs`, and `enforcement.rs` voices it. The arm is still
        // spelled out rather than folded into a catch-all because the match
        // is deliberately exhaustive -- an appended IDL code must fail the
        // build here rather than journal as something else.
        Refusal::Capacity => "capacity",
    }
}

fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Granted => "granted",
        Outcome::Denied => "denied",
        Outcome::TimedOut => "timed_out",
        Outcome::Unavailable => "unavailable",
        Outcome::Unsupported => "unsupported",
        Outcome::Busy => "busy",
        Outcome::LayoutHeld => "layout_held",
    }
}

fn consent_state_label(state: ConsentState) -> &'static str {
    match state {
        ConsentState::Queued => "queued",
        ConsentState::Shown => "shown",
        ConsentState::Closed => "closed",
    }
}

fn wire_persistence_label(p: WirePersistence) -> &'static str {
    match p {
        WirePersistence::Once => "once",
        WirePersistence::WhileRunning => "while_running",
        WirePersistence::UntilRevoked => "until_revoked",
        WirePersistence::Always => "always",
    }
}

fn rung_label(rung: PersistenceRung) -> &'static str {
    match rung {
        PersistenceRung::Once => "once",
        PersistenceRung::WhileRunning => "while_running",
    }
}

fn issuer_label(issuer: Issuer) -> &'static str {
    match issuer {
        Issuer::HumanConsent => "human_consent",
        Issuer::AutoApprovePolicy => "auto_approve_policy",
        #[cfg(any(test, feature = "scripted-consent"))]
        Issuer::ScriptedConsent => "scripted_consent",
    }
}

/// The recorder's private cause taxonomy for a refused handshake. The wire
/// stays uniform `auth_failed` (identity-probing resistance); this label
/// carries no client-controlled text, so a hostile `credential_type` cannot
/// smuggle itself in twice.
pub(crate) fn auth_cause_class(cause: &RejectionCause) -> &'static str {
    match cause {
        RejectionCause::UnsupportedScheme { .. } => "unsupported_scheme",
        RejectionCause::UnknownIdentity => "unknown_identity",
        RejectionCause::BadToken => "bad_token",
        RejectionCause::PeerCredMismatch { .. } => "peercred_mismatch",
    }
}

/// The class for the third handshake outcome: infrastructure failure, not a
/// judgement on the credential ([`crate::identity::VerifyOutcome::Unavailable`]).
pub(crate) const VERIFIER_UNAVAILABLE_CLASS: &str = "verifier_unavailable";

/// [`Event::PetitionUndelivered::reason`] classes -- a fixed taxonomy, so
/// the entry never embeds a `Display` rendering that could carry
/// client-controlled text.
///
/// The connection was no longer bound (the fatal goodbye, or teardown):
/// the decision was consumed from the pending registry and is gone. This
/// is the common one -- an agent that dies while its prompt is up.
pub(crate) const UNDELIVERED_CONNECTION_DEAD: &str = "connection_dead";

/// The resolution was addressed to a different connection: a routing bug
/// in the embedder, recorded rather than swallowed.
pub(crate) const UNDELIVERED_WRONG_CONNECTION: &str = "wrong_connection";

/// The grant handle the resolution names is not a grant object on this
/// connection.
pub(crate) const UNDELIVERED_UNKNOWN_GRANT: &str = "unknown_grant_object";

/// The handle had already resolved: the exactly-once guard refused a
/// second resolution before anything was minted or sent.
pub(crate) const UNDELIVERED_ALREADY_RESOLVED: &str = "already_resolved";

/// The grant-table insert failed at delivery time (unreachable in
/// practice; the connection dies fatal `internal`).
pub(crate) const UNDELIVERED_INSERT_FAILED: &str = "insert_failed";

/// The decision was recorded and the row minted, but the terminal never
/// reached the wire. Unlike every other class this one accompanies a
/// `petition_resolved` entry: authority *did* change, the client just
/// never learned of it.
pub(crate) const UNDELIVERED_TRANSPORT: &str = "transport";

// ---------------------------------------------------------------------------
// The hand-rolled JSON emitter
// ---------------------------------------------------------------------------

/// Open a field: writes the separating comma (unless the enclosing object
/// is still empty) then the quoted key and its colon.
///
/// The "is the object empty" test is `out.ends_with('{')`, which is exact
/// by construction: a fresh object -- top level or nested -- leaves `{` as
/// the last byte, and no *value* this emitter writes can end with `{` (a
/// nested object is closed before its parent continues). That makes comma
/// placement structurally impossible to get wrong, which is the failure
/// mode a hand-rolled emitter actually has.
fn key(out: &mut String, k: &str) {
    if !out.ends_with('{') {
        out.push(',');
    }
    push_json_string(out, k);
    out.push(':');
}

/// The `realm_spawned` entry's confinement object (P2.6.2, #186, D-036(4)
/// and (10)).
///
/// **The nesting is the claim.** Everything under `parent_observed` is a
/// value `vitrind` itself read out of `/proc` after the child existed;
/// everything under `child_asserted` is a number the child sent. A
/// substituted helper can put anything it likes in the second group, which is
/// exactly why nothing in it is what licensed the spawn -- and why a reader
/// must be able to tell the two apart without knowing this code.
///
/// `seccomp` was written as an explicit `not-applied` string rather than
/// omitted, on this file's own rule: absent information is an explicit value,
/// never a missing key. `landlock` was such a string until P2.6.3 (#187) made
/// it an object, and `seccomp` became one at P2.6.4 (#188) when a filter
/// started being installed -- carrying a row count and an instruction count,
/// which are a SIZE and not a policy. At `--isolation=off` it is `null`, which
/// is the same rule applied to a session where no helper ran.
///
/// # The one field above the line that the child supplied
///
/// `shim_host_pid` arrives in a helper frame. It is written under
/// `parent_observed` anyway, and the reason has to be stated here because
/// this is where a reader meets it: `vitrind` refuses the spawn unless
/// `/proc/<pid>/status` shows that pid's parent is the supervisor it spawned
/// and an `NSpid:` of exactly two entries ending in `1`, and unless
/// `/proc/<pid>/exe` names the shim it bound into the realm. The number was
/// reported; the process it names was verified. A decoy pid fails all three
/// checks and no entry is written at all.
///
/// Everything else above the line is a direct read, including `writable`,
/// which is measured from `/proc/<shim>/mountinfo` on the spawn it describes.
fn write_isolation(out: &mut String, facts: &crate::spawn::IsolationFacts) {
    out.push_str(",\"isolation\":{");
    out.push_str("\"applied_profile\":");
    push_json_string(out, facts.applied_profile);
    // Landlock (P2.6.3, #187) is an object rather than a string, because one
    // string cannot carry the two facts a reader needs and neither is
    // derivable from the other: what this core ASKED for (a parent fact, the
    // session's `--landlock`) and what the realm's PID 1 said it GOT (child
    // asserted). `requested: highest, obtained_rung: 3` on a kernel that
    // reports 9 is a ladder fallback; `requested: abi:3` with the same
    // numbers is an operator's cap. A single field would render those two
    // sessions identically.
    out.push_str(",\"landlock\":{");
    out.push_str("\"requested\":");
    match facts.landlock_requested {
        Some(request) => push_json_string(out, &request.to_string()),
        None => out.push_str("null"),
    }
    out.push_str(",\"obtained_rung\":");
    match facts.landlock_rung {
        Some(rung) => out.push_str(&rung.to_string()),
        None => out.push_str("null"),
    }
    out.push_str(",\"kernel_abi\":");
    match facts.landlock_kernel_abi {
        Some(abi) => out.push_str(&abi.to_string()),
        None => out.push_str("null"),
    }
    // Whether this BUILD, rather than the kernel or the operator, is what
    // held the rung down (P2.6.3, #187). A parent conclusion about a
    // child-asserted number -- `plan_rung` over the reported ABI and this
    // build's own `LANDLOCK_BUILD_MAX_RUNG`, the same function the helper
    // planned with -- so a kernel newer than this build reads as `true` here
    // rather than as a silent rung. `vitrind --print-floor` prints the
    // constant it was measured against.
    out.push_str(",\"clamped_by_build\":");
    match facts.landlock_clamped_by_build {
        Some(clamped) => out.push_str(if clamped { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    // The label, spelled in the object rather than left to the reader's
    // knowledge of which group a key sits in: these two numbers are the only
    // child-asserted values written above the `child_asserted` block, because
    // the object they belong to is about the session's *selection* too.
    //
    // **It is a claim about numbers, so it is written only where there are
    // numbers.** Until an adversarial pass caught it this string was
    // unconditional, and the object then read
    // `{"obtained_rung":0,"kernel_abi":null,"clamped_by_build":null,
    // "rung_evidence":"child-asserted"}` at `--landlock=off` and with every
    // field null at `--isolation=off` -- attaching a provenance claim to an
    // absence. Provenance for nothing is not the safe direction of a mistake:
    // it invites a reader to treat "a child said so" as the reason a field is
    // empty, when the truth is that no child was asked.
    //
    // The predicate is the ABI number rather than the rung, because the ABI is
    // what the child had to *ask the kernel for*: the helper issues
    // `landlock_create_ruleset(NULL, 0, VERSION)` only on the path where it
    // then builds a ruleset, so `kernel_abi: Some(_)` is exactly "a child
    // measured something and reported it". A rung of 0 is not -- it is what
    // `--landlock=off` produces, and the parent already knew that from its own
    // selection. The rung side is kept in the test anyway (`rung > 0`), so a
    // future path that reports a real rung without an ABI still gets labelled
    // rather than silently losing its provenance.
    // The app's second domain (P2.6.11, #335): whether this core told the shim
    // to build it. A parent fact about the shim's argv, written beside the
    // request because it is the other half of the session's selection --
    // `--app-landlock=off` with `--landlock=highest` is the positive control,
    // and without this key its journal would read exactly like a shipped
    // session's. `null` at `--isolation=off`, where there is no realm.
    out.push_str(",\"app_domain\":");
    match facts.landlock_app_domain {
        Some(requested) => out.push_str(if requested { "true" } else { "false" }),
        None => out.push_str("null"),
    }
    let rung_evidence =
        facts.landlock_kernel_abi.is_some() || facts.landlock_rung.is_some_and(|rung| rung > 0);
    out.push_str(",\"rung_evidence\":");
    if rung_evidence {
        push_json_string(out, "child-asserted");
    } else {
        // This file's rule holds: absent information is an explicit value,
        // never a missing key. What changed is which value is honest.
        out.push_str("null");
    }
    out.push('}');
    // Seccomp (P2.6.4, #188) is an object rather than a string, on the same
    // reasoning that made `landlock` one at #187 and with one extra warning
    // attached, because this is the field most likely to be misread.
    //
    // **It reports a SIZE, never a policy.** `rows` is how many entries of the
    // deny-list table the realm's PID 1 compiled and `instructions` is what
    // that came to in classic BPF; neither says what the filter denies, and no
    // number here is a completeness claim. The table is a build constant --
    // `vitrind --print-seccomp` prints it, one row per denied syscall with the
    // PRD Doc 2 §15 escape class it closes -- and what a realm actually
    // refuses is measured from inside by
    // `tests/integration/test_real_seccomp.py`, with a positive control per
    // row. A reader who takes `rows: 13` for "syscall-confined" has read a
    // deny-list as an allow-list.
    //
    // Until #188 this key was the string `not-applied (P2.6.4)`, which was the
    // honest value while nothing installed a filter. It is written as an
    // explicit `null` at `--isolation=off` on this file's own rule -- absent
    // information is an explicit value, never a missing key.
    out.push_str(",\"seccomp\":");
    match (facts.seccomp_rows, facts.seccomp_instructions) {
        (Some(rows), Some(instructions)) => {
            out.push_str(&format!(
                "{{\"rows\":{rows},\"instructions\":{instructions},\"evidence\":"
            ));
            push_json_string(out, "child-asserted");
            out.push('}');
        }
        _ => out.push_str("null"),
    }

    out.push_str(",\"parent_observed\":{");
    let mut first = true;
    let mut key = |out: &mut String, k: &str| {
        if !first {
            out.push(',');
        }
        first = false;
        push_json_string(out, k);
        out.push(':');
    };
    key(out, "namespaces_verified");
    out.push('[');
    for (i, ns) in facts.namespaces_verified.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_string(out, ns);
    }
    out.push(']');
    key(out, "root_dev_differs");
    push_json_bool_or_null(out, facts.root_dev_differs);
    key(out, "canaries_probed");
    out.push_str(&facts.canaries_probed.to_string());
    key(out, "canaries_unreachable");
    push_json_bool_or_null(out, facts.canaries_unreachable);
    key(out, "setgroups_denied");
    push_json_bool_or_null(out, facts.setgroups_denied);
    // Not a guarantee -- a residual, measured. `deny` blocks the setgroups
    // *call*; it drops nothing, and an unprivileged realm has no window in
    // which to drop them itself. This is what it kept.
    key(out, "supplementary_groups_retained");
    match facts.supplementary_groups_retained {
        Some(n) => out.push_str(&n.to_string()),
        None => out.push_str("null"),
    }
    key(out, "uid_map");
    push_json_str_or_null(out, facts.uid_map.as_deref());
    key(out, "gid_map");
    push_json_str_or_null(out, facts.gid_map.as_deref());
    key(out, "realm_uid");
    out.push_str(&facts.realm_uid.to_string());
    key(out, "realm_gid");
    out.push_str(&facts.realm_gid.to_string());
    key(out, "host_uid");
    out.push_str(&facts.host_uid.to_string());
    key(out, "supervisor_pid");
    out.push_str(&facts.supervisor_pid.to_string());
    key(out, "shim_host_pid");
    match facts.shim_host_pid {
        Some(pid) => out.push_str(&pid.to_string()),
        None => out.push_str("null"),
    }
    key(out, "handshake_ms");
    out.push_str(&facts.handshake_ms.to_string());
    // Two keys, not one string. `writable` is the list the core *measured*
    // from `/proc/<shim>/mountinfo` on this spawn; `writable_source` says how
    // the entry came by it, because "measured and short", "nothing to
    // measure" and "could not read it" are three different facts and a
    // reader auditing one entry has to be able to tell them apart. It was a
    // hardcoded sentence under `parent_observed` until an adversarial review
    // named that for what it was.
    key(out, "writable");
    match &facts.writable {
        crate::spawn::WritableSet::Measured(mounts) => {
            out.push('[');
            for (i, m) in mounts.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_json_string(out, m);
            }
            out.push(']');
        }
        _ => out.push_str("null"),
    }
    key(out, "writable_source");
    match &facts.writable {
        crate::spawn::WritableSet::Measured(_) => {
            push_json_string(out, "measured from /proc/<shim>/mountinfo")
        }
        crate::spawn::WritableSet::Unconfined => push_json_string(
            out,
            "not measured (--isolation=off: no mount namespace, so the realm's writable set is \
             everything this uid can write)",
        ),
        crate::spawn::WritableSet::Unreadable(why) => {
            push_json_string(out, &format!("UNREADABLE: {why}"))
        }
    }
    key(out, "stdio");
    push_json_string(out, facts.stdio);
    key(out, "storage_reused");
    out.push_str(if facts.storage_reused {
        "true"
    } else {
        "false"
    });
    out.push('}');

    out.push_str(",\"child_asserted\":{");
    out.push_str("\"mount_count\":");
    match facts.mount_count {
        Some(n) => out.push_str(&n.to_string()),
        None => out.push_str("null"),
    }
    out.push_str(",\"mount_fingerprint\":");
    match facts.mount_fingerprint {
        Some(f) => push_json_string(out, &format!("{}:{f:016x}", facts.fingerprint_alg())),
        None => out.push_str("null"),
    }
    out.push('}');
    out.push('}');
}

fn push_json_bool_or_null(out: &mut String, value: Option<bool>) {
    match value {
        Some(true) => out.push_str("true"),
        Some(false) => out.push_str("false"),
        None => out.push_str("null"),
    }
}

fn push_json_str_or_null(out: &mut String, value: Option<&str>) {
    match value {
        Some(v) => push_json_string(out, v),
        None => out.push_str("null"),
    }
}

fn field_str(out: &mut String, k: &str, v: &str) {
    key(out, k);
    push_json_string(out, v);
}

fn field_display(out: &mut String, k: &str, v: impl std::fmt::Display) {
    key(out, k);
    // Ids render through their canonical `Display` (`conn-1`, `grant-7`,
    // `petition-3`) -- the same tokens the core's `tracing` output uses, so
    // a human correlating the two sees identical strings. Escaped like any
    // other string even though these renderings are ASCII by construction.
    push_json_string(out, &v.to_string());
}

/// A list of IP addresses, each as its canonical text.
fn field_addresses(out: &mut String, k: &str, addresses: &[IpAddr]) {
    key(out, k);
    out.push('[');
    for (i, address) in addresses.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_string(out, &address.to_string());
    }
    out.push(']');
}

fn field_u64(out: &mut String, k: &str, v: u64) {
    key(out, k);
    let _ = write!(out, "{v}");
}

fn field_i64(out: &mut String, k: &str, v: i64) {
    key(out, k);
    let _ = write!(out, "{v}");
}

fn field_bool(out: &mut String, k: &str, v: bool) {
    key(out, k);
    out.push_str(if v { "true" } else { "false" });
}

fn field_null(out: &mut String, k: &str) {
    key(out, k);
    out.push_str("null");
}

fn open_object(out: &mut String, k: &str) {
    key(out, k);
    out.push('{');
}

fn close_object(out: &mut String) {
    out.push('}');
}

/// Write `s` as a JSON string literal, quotes included.
///
/// Escapes exactly: `"`, `\`, every C0 control (U+0000..=U+001F, using
/// JSON's two-character forms where they exist and `\u00XX` otherwise), and
/// DEL (U+007F). DEL is not *required* to be escaped by RFC 8259, but a raw
/// DEL in a log line is a terminal hazard and no reader loses information:
/// `` decodes back to exactly the same character.
///
/// Everything else passes through verbatim, including multi-byte UTF-8 and
/// the C1 controls (U+0080..=U+009F, which are legal JSON string content).
/// The input is `&str`, so it is valid UTF-8 by type and the output is
/// therefore always a valid JSON string -- there is no invalid-sequence
/// case to handle, and no truncation: the wire already bounds every string
/// that reaches here, and a silently truncated identity in a log would be a
/// lie about what was presented.
fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c < ' ' || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---------------------------------------------------------------------------
// The recorder
// ---------------------------------------------------------------------------

/// Why [`Recorder::create`] could not open the log. Always fatal at startup
/// (module docs): an operator who asked for a flight recorder and cannot
/// have one learns it before the session, not after.
#[derive(Debug)]
pub(crate) struct RecorderError {
    path: PathBuf,
    source: io::Error,
}

impl std::fmt::Display for RecorderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "flight-recorder log {} could not be opened for append: {}",
            self.path.display(),
            self.source
        )
    }
}

impl std::error::Error for RecorderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// What a refusal run repeats, beside its grant and verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunAnswer {
    /// With why, for a connection outside its grant.
    Denied(Refusal, Option<OutOfReach>),
    /// The same act, judged stale the same way.
    Stale {
        node: u32,
        expected_epoch: u32,
        current_epoch: u32,
        cause: crate::semantic::Moved,
    },
}

/// One refusal run: what is repeating on one connection, and how many
/// repeats have been swallowed since the last line written for it. See the
/// module docs for why refusals are bounded this way and why admissions
/// never are.
#[derive(Debug)]
struct RefusalRun {
    grant_wire_id: u32,
    verb: Verb,
    connect: Option<EgressAsk>,
    answer: RunAnswer,
    grant_row: Option<GrantId>,
    /// Swallowed since the last line written for this run.
    suppressed: u64,
    /// Refusals in the run so far, the individually written one included.
    total: u64,
    /// Monotonic offset at which the current accumulation window opened.
    window_opened: Duration,
    /// Monotonic offset of the run's latest refusal. A run quiet for
    /// [`REFUSAL_SUMMARY_INTERVAL`] gives its slot to a new one.
    last_seen: Duration,
}

/// Whose refusal runs share a bound: a connection's, and apart from its own,
/// those of each realm whose apps' connections were judged on it (P2.7.3).
/// The egress proxy asks for every realm on one connection.
type RunsKey = (ConnectionId, Option<RealmId>);

/// The open refusal runs of one [`RunsKey`].
#[derive(Debug, Default)]
struct ConnectionRuns {
    /// At most [`MAX_RUNS_PER_CONNECTION`].
    runs: Vec<RefusalRun>,
    /// Refusals that fit no run: since the last overflow line, and ever.
    overflow_suppressed: u64,
    overflow_total: u64,
    /// When the last overflow line was written; `None` before the first.
    overflow_written: Option<Duration>,
}

/// The allowance of recovery attempts: [`RECOVERY_ATTEMPTS`] in a burst,
/// [`RECOVERY_BACKOFF`] apart, one earned back every [`RECOVERY_REFILL`].
/// Takes the time as an argument so that its arithmetic is testable.
#[derive(Debug)]
struct RecoveryBudget {
    left: u32,
    /// Refill is counted from here.
    refilled_at: Duration,
    not_before: Duration,
}

impl RecoveryBudget {
    fn new() -> Self {
        Self {
            left: RECOVERY_ATTEMPTS,
            refilled_at: Duration::ZERO,
            not_before: Duration::ZERO,
        }
    }

    /// Spend one attempt at `now`, if there is one to spend.
    fn take(&mut self, now: Duration) -> bool {
        while self.left < RECOVERY_ATTEMPTS
            && now.saturating_sub(self.refilled_at) >= RECOVERY_REFILL
        {
            self.left += 1;
            self.refilled_at += RECOVERY_REFILL;
        }
        if self.left == 0 || now < self.not_before {
            return false;
        }
        if self.left == RECOVERY_ATTEMPTS {
            // A full allowance earns nothing, so the clock starts here.
            self.refilled_at = now;
        }
        self.left -= 1;
        self.not_before = now.saturating_add(RECOVERY_BACKOFF);
        true
    }
}

/// The blocks the log owns past its own end (module docs).
#[derive(Debug)]
struct Reserve {
    /// The file's length, as far as this recorder's own writes explain it.
    end: u64,
    /// Allocated up to here.
    until: u64,
    /// After a refusal, no further attempt before this offset.
    not_before: Duration,
    /// The filesystem cannot do it; said once, never asked again.
    unsupported: bool,
}

impl Reserve {
    fn new(file: &File) -> Self {
        let end = file.metadata().map(|m| m.len()).unwrap_or(0);
        Self {
            end,
            until: end,
            not_before: Duration::ZERO,
            unsupported: false,
        }
    }

    /// Allocate until [`RESERVE_BYTES`] lie past the end. Each step is a
    /// range not asked for before: a tmpfs that runs out half-way through a
    /// range drops what that call allocated, and must not drop more.
    fn top_up(&mut self, file: &File, now: Duration) {
        if self.unsupported || now < self.not_before {
            return;
        }
        self.until = self.until.max(self.end);
        while self.until + RESERVE_STEP <= self.end + RESERVE_BYTES {
            match rustix::fs::fallocate(
                file,
                rustix::fs::FallocateFlags::KEEP_SIZE,
                self.until,
                RESERVE_STEP,
            ) {
                Ok(()) => self.until += RESERVE_STEP,
                Err(rustix::io::Errno::OPNOTSUPP | rustix::io::Errno::NOSYS) => {
                    self.unsupported = true;
                    tracing::warn!(
                        "the flight recorder's filesystem cannot reserve space ahead of the \
                         log, so anything that fills that filesystem stops the recorder at once"
                    );
                    return;
                }
                Err(_) => {
                    self.not_before = now.saturating_add(RECOVERY_BACKOFF);
                    return;
                }
            }
        }
    }

    /// Give back what was not used. Only when the file is exactly as long as
    /// this recorder's own writes made it: two runs may share a file, and
    /// cutting it at a length that is out of date would lose the other's
    /// lines.
    fn release(&self, file: &File) {
        if self.until > self.end && file.metadata().is_ok_and(|m| m.len() == self.end) {
            let _ = file.set_len(self.end);
        }
    }
}

/// The one flight-recorder handle of a core process (module docs: there are
/// deliberately no other write sites). One log file per run.
#[derive(Debug)]
pub(crate) struct Recorder {
    /// `None` while a write failure has this recorder latched degraded --
    /// no write is attempted at capture rate, so a full disk cannot
    /// produce an error storm. Lifted only by [`Recorder::try_recover`],
    /// on the bounded budget below.
    file: Option<File>,
    path: PathBuf,
    run_id: String,
    /// Next `seq`; strictly increasing from 1, never reused, and assigned
    /// even for entries that are then dropped, so a gap in `seq` is exactly
    /// the evidence that entries were lost.
    seq: u64,
    started: Instant,
    dropped: u64,
    /// Recovery attempts made this run, for the entry that reports one.
    recovery_attempts: u32,
    recovery: RecoveryBudget,
    reserve: Reserve,
    /// Whether the next line must be prefixed with `\n` because a write
    /// failed part-way and may have left an unterminated fragment.
    fragment_pending: bool,
    /// Open refusal runs. An entry lives until its connection's teardown.
    refusal_runs: BTreeMap<RunsKey, ConnectionRuns>,
}

/// Open `path` for append with the file's privacy enforced on the
/// descriptor rather than merely requested at creation -- the module docs
/// argue why `OpenOptions::mode` alone is not enough.
fn open_append(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    // `fstat` through the descriptor: a symlink resolved to something that
    // is not a regular file (a fifo would block the compositor, a device
    // could be anything) is refused rather than written into.
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "flight-recorder log must be a regular file",
        ));
    }
    // `fchmod` on the fd -- no path, so no TOCTOU window -- and
    // unconditional, so it costs one syscall at startup and needs no
    // "whose uid is this" logic: a file this process cannot chmod is a
    // file it must not append identities to, and the error says so.
    let mode = meta.permissions().mode() & 0o777;
    file.set_permissions(Permissions::from_mode(0o600))?;
    if mode != 0o600 {
        tracing::warn!(
            path = %path.display(),
            previous_mode = format!("{mode:04o}"),
            "flight-recorder log existed with wider permissions; tightened to 0600"
        );
    }
    Ok(file)
}

impl Recorder {
    /// Open (creating if absent, never truncating) the run's log at `path`,
    /// creating any missing parent directories `0700` and the file `0600`.
    /// Fails loudly rather than degrading: see the module docs on why
    /// creation and mid-run write failures get different answers.
    pub fn create(path: &Path) -> Result<Self, RecorderError> {
        let fail = |source: io::Error| RecorderError {
            path: path.to_path_buf(),
            source,
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(fail)?;
            }
        }
        let file = open_append(path).map_err(fail)?;
        Ok(Self::with_file(file, path.to_path_buf()))
    }

    /// The shared constructor behind [`Recorder::create`]: everything after
    /// the file exists. `run_id` is `<pid>-<unix-ms>`, unique enough to tell
    /// two runs apart inside one file without pulling a randomness
    /// dependency into the TCB.
    fn with_file(file: File, path: PathBuf) -> Self {
        let mut reserve = Reserve::new(&file);
        reserve.top_up(&file, Duration::ZERO);
        Self {
            file: Some(file),
            path,
            run_id: format!("{}-{}", std::process::id(), wall_ms()),
            seq: 1,
            started: Instant::now(),
            dropped: 0,
            recovery_attempts: 0,
            recovery: RecoveryBudget::new(),
            reserve,
            fragment_pending: false,
            refusal_runs: BTreeMap::new(),
        }
    }

    /// The run identifier stamped on every line of this run.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// How many entries were lost after a write failure latched the
    /// recorder degraded. Nonzero means the log is incomplete -- and a gap
    /// in `seq` marks exactly where.
    pub fn dropped_entries(&self) -> u64 {
        self.dropped
    }

    /// Whether a write failure has latched this recorder degraded.
    pub fn is_degraded(&self) -> bool {
        self.file.is_none()
    }

    /// Recovery attempts spent this run -- how the bounding of
    /// [`Recorder::try_recover`] is asserted rather than assumed.
    #[cfg(test)]
    pub fn recovery_attempts(&self) -> u32 {
        self.recovery_attempts
    }

    /// Record one proactive expiry sweep's result -- the ids
    /// [`GrantTable::expire_due`](crate::grants::GrantTable::expire_due)
    /// just flipped, i.e. grants that died *without* a use and would
    /// otherwise appear in no entry at all. One call per sweep, so the
    /// runtime's armed calloop timer (`session::sweep`) has exactly one
    /// recorder call shape and no loop of its own; an empty sweep writes
    /// nothing, which is what lets that timer run every second without
    /// turning a quiet session's log into a heartbeat file.
    pub fn record_expiry_sweep(&mut self, expired: &[GrantId]) {
        for &grant_id in expired {
            self.record(Event::GrantExpired { grant_id });
        }
    }

    /// Record one revocation's result: the ids
    /// [`GrantTable::revoke`](crate::grants::GrantTable::revoke) or
    /// [`GrantTable::revoke_principal`](crate::grants::GrantTable::revoke_principal)
    /// newly revoked, tagged with how wide the act was
    /// ([`REVOKE_SCOPE_GRANT`] / [`REVOKE_SCOPE_PRINCIPAL`]) and what
    /// decided it ([`REVOKE_CAUSE_DEAD_MAN`] / [`REVOKE_CAUSE_OPERATOR`]).
    ///
    /// An empty slice writes nothing, which is why the dead-man switch
    /// records its own [`Event::DeadManTriggered`] separately: a gesture
    /// that revoked nothing still happened.
    pub fn record_revocations(
        &mut self,
        revoked: &[GrantId],
        scope: &'static str,
        cause: &'static str,
    ) {
        for &grant_id in revoked {
            self.record(Event::GrantRevoked {
                grant_id,
                transition: "active_to_revoked",
                scope,
                cause,
            });
        }
    }

    /// Record one entry: assemble the whole line in memory, then hand it to
    /// a single `write(2)`. Infallible by design -- a diagnostic must never
    /// be able to fail an authority path (module docs), so a write failure
    /// degrades loudly here instead of propagating to the caller.
    ///
    /// This is also where the two bounding policies live, both of them
    /// *before* any line is rendered so neither can be bypassed by a
    /// future caller: the degraded-recorder recovery attempt, and the
    /// refusal-run aggregation. An [`UseOutcome::Admitted`] entry passes
    /// through both untouched -- B1.
    pub fn record(&mut self, event: Event<'_>) {
        // A degraded recorder gets its bounded chance to come back before
        // this entry is considered lost, so recovery lands *inside* the
        // gap it describes rather than after it.
        self.try_recover(false);
        // Refusal bounding, and the run-ending flushes that make an
        // aggregated count land before the line that ended its run.
        if !self.admit_use_entry(&event) {
            return;
        }
        let line = self.render(&event);
        self.write_line(&line);
    }

    /// Close the run: one *forced* recovery attempt (shutdown happens
    /// once, so a single extra `open`+`write` cannot storm), every open
    /// refusal run flushed, then the footer. A transient write failure
    /// therefore still ends with a `run_ended` naming the total lost --
    /// the file-only evidence the module docs promise.
    pub fn finish(&mut self) {
        self.try_recover(true);
        self.flush_all_refusal_runs();
        let dropped = self.dropped;
        self.record(Event::RunEnded {
            dropped_entries: dropped,
        });
        if let Some(file) = self.file.as_ref() {
            self.reserve.release(file);
        }
    }

    /// Assemble one complete line: the envelope, then the kind-specific
    /// body. Consumes the entry's `seq` whether or not the line is
    /// ultimately written, so a dropped entry leaves a hole rather than a
    /// silent renumbering.
    fn render(&mut self, event: &Event<'_>) -> String {
        let seq = self.seq;
        self.seq += 1;
        let mut line = String::with_capacity(256);
        line.push('{');
        field_u64(&mut line, "schema_version", u64::from(SCHEMA_VERSION));
        field_str(&mut line, "run_id", &self.run_id);
        field_u64(&mut line, "seq", seq);
        // `u64::MAX` microseconds is ~584,000 years of uptime; the
        // saturating cast is a formality that keeps the TCB panic-free.
        field_u64(
            &mut line,
            "mono_us",
            self.started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
        );
        field_u64(&mut line, "wall_ms", wall_ms());
        field_str(&mut line, "kind", event.kind());
        event.write_body(&mut line);
        line.push('}');
        line.push('\n');
        line
    }

    /// Try to lift a degraded latch, on the [`RecoveryBudget`] the module
    /// docs state -- unless `forced`, which [`Recorder::finish`] uses for its
    /// single shutdown attempt.
    ///
    /// A successful reopen writes [`Event::RecordingResumed`] first, so
    /// the gap in `seq` immediately before it is self-describing.
    fn try_recover(&mut self, forced: bool) {
        if self.file.is_some() {
            return;
        }
        if !forced && !self.recovery.take(self.started.elapsed()) {
            return;
        }
        self.recovery_attempts += 1;
        let Ok(file) = open_append(&self.path) else {
            return;
        };
        // The length may be anything by now; `write_line` tops up.
        self.reserve = Reserve {
            unsupported: self.reserve.unsupported,
            ..Reserve::new(&file)
        };
        self.file = Some(file);
        let resumed = Event::RecordingResumed {
            dropped_entries: self.dropped,
            attempt: self.recovery_attempts,
        };
        let line = self.render(&resumed);
        // Straight to the write site: `record` would re-enter recovery.
        // If this write fails too, the latch simply re-arms and the
        // attempt is spent -- which is what bounds the retry.
        self.write_line(&line);
        if self.file.is_some() {
            tracing::warn!(
                path = %self.path.display(),
                dropped_entries = self.dropped,
                attempt = self.recovery_attempts,
                "flight recorder RESUMED after a write failure; the gap in `seq` before this \
                 point is the entries lost while degraded"
            );
        }
    }

    /// The refusal-flood bound (module docs). Returns whether `event`
    /// should be written as its own line.
    ///
    /// **B1 lives in the first arm**: an admitted use is always written,
    /// and the only thing its arm does besides return `true` is *end* any
    /// refusal run on that grant -- it is structurally impossible for this
    /// function to suppress an admission.
    fn admit_use_entry(&mut self, event: &Event<'_>) -> bool {
        match *event {
            Event::UseDecision {
                connection,
                grant_wire_id,
                verb,
                outcome:
                    &UseOutcome::Admitted { .. }
                    | &UseOutcome::Owed { .. }
                    | &UseOutcome::Connecting { .. },
                ..
            } => {
                // A success ends its own verb's runs, exactly as it clears the
                // chokepoint's wire-side coalescing marks.
                //
                // **`Owed` belongs in this arm and not the other** (issue
                // #343). The run this ends is a run of *refusals*, and an
                // admission whose terminal is owed is not one: the chain said
                // yes, the rung is spent, and the client is going to be
                // answered. Folding it in with the refusals would let a
                // successful ask be suppressed as a repeat, which is the one
                // thing B1 says this function may never do.
                //
                // Only its own verb's: another verb is still being refused,
                // and ending those runs too would let one cheap admission buy
                // a line for each of them.
                self.end_runs(connection, |run| {
                    run.grant_wire_id == grant_wire_id && run.verb == verb
                });
                true
            }
            Event::UseDecision {
                connection,
                grant_wire_id,
                verb,
                grant_row,
                connect,
                outcome: &UseOutcome::Refused { code, reach, .. },
                ..
            } => {
                let answer = RunAnswer::Denied(code, reach);
                self.note_refusal(connection, grant_wire_id, grant_row, verb, connect, answer)
            }
            Event::UseDecision {
                connection,
                grant_wire_id,
                verb,
                outcome:
                    &UseOutcome::Stale {
                        grant,
                        node,
                        expected_epoch,
                        current_epoch,
                        cause,
                        ..
                    },
                ..
            } => {
                let answer = RunAnswer::Stale {
                    node,
                    expected_epoch,
                    current_epoch,
                    cause,
                };
                self.note_refusal(connection, grant_wire_id, Some(grant), verb, None, answer)
            }
            // A closing connection's runs are summarized before its
            // teardown line, so the story ends with nothing outstanding.
            Event::ConnectionTeardown { connection, .. } => {
                self.end_connection_runs(connection);
                true
            }
            _ => true,
        }
    }

    /// Fold one refused or stale use into its run. Returns whether it earns
    /// its own line: `true` for the first of a run, `false` for a repeat,
    /// whose count surfaces in a [`Event::UseRefusalSummary`] instead, and
    /// `false` for one that fits no run, which only the
    /// [`Event::UseRefusalOverflow`] count shows.
    fn note_refusal(
        &mut self,
        connection: ConnectionId,
        grant_wire_id: u32,
        grant_row: Option<GrantId>,
        verb: Verb,
        connect: Option<&EgressAsk>,
        answer: RunAnswer,
    ) -> bool {
        let now = self.started.elapsed();
        let realm = connect.and_then(|ask| match &ask.asker {
            EgressAsker::Principal => None,
            EgressAsker::Realm(realm) => Some(realm.clone()),
        });
        let key = (connection, realm);
        let open = self.refusal_runs.entry(key.clone()).or_default();
        if let Some(run) = open.runs.iter_mut().find(|run| {
            run.grant_wire_id == grant_wire_id
                && run.verb == verb
                && run.answer == answer
                && run.connect.as_ref() == connect
        }) {
            run.total += 1;
            run.suppressed += 1;
            run.last_seen = now;
            // A *sustained* flood must stay visible while it is happening,
            // so a long run reports periodically instead of only when it
            // ends.
            if now.saturating_sub(run.window_opened) >= REFUSAL_SUMMARY_INTERVAL {
                let summary = take_summary(connection, run, now);
                self.write_summary(summary);
            }
            return false;
        }
        let mut ended = None;
        if open.runs.len() >= MAX_RUNS_PER_CONNECTION {
            let quietest = (0..open.runs.len())
                .min_by_key(|&i| open.runs[i].last_seen)
                .filter(|&i| {
                    now.saturating_sub(open.runs[i].last_seen) >= REFUSAL_SUMMARY_INTERVAL
                });
            let Some(quietest) = quietest else {
                // Every slot is busy: count it, and say so at most once per
                // interval. The first one is said at once.
                open.overflow_suppressed += 1;
                open.overflow_total += 1;
                if open
                    .overflow_written
                    .is_none_or(|at| now.saturating_sub(at) >= REFUSAL_SUMMARY_INTERVAL)
                {
                    let summary = take_overflow(key, open, now);
                    self.write_summary(summary);
                }
                return false;
            };
            ended = take_summary(connection, &mut open.runs.swap_remove(quietest), now);
        }
        open.runs.push(RefusalRun {
            grant_wire_id,
            verb,
            connect: connect.cloned(),
            answer,
            grant_row,
            suppressed: 0,
            total: 1,
            window_opened: now,
            last_seen: now,
        });
        self.write_summary(ended);
        true
    }

    /// Write a count that was taken, if there was one.
    fn write_summary(&mut self, summary: Option<Event<'static>>) {
        if let Some(summary) = summary {
            let line = self.render(&summary);
            self.write_line(&line);
        }
    }

    /// End the runs of `connection` that `ends` picks, writing what each of
    /// them still had outstanding.
    fn end_runs(&mut self, connection: ConnectionId, ends: impl Fn(&RefusalRun) -> bool) {
        let now = self.started.elapsed();
        let mut summaries = Vec::new();
        for (_, open) in self
            .refusal_runs
            .range_mut((connection, None)..)
            .take_while(|((of, _), _)| *of == connection)
        {
            open.runs.retain_mut(|run| {
                let ending = ends(run);
                if ending {
                    summaries.extend(take_summary(connection, run, now));
                }
                !ending
            });
        }
        for summary in summaries {
            self.write_summary(Some(summary));
        }
    }

    /// End everything `connection` has open, its overflow counts included.
    fn end_connection_runs(&mut self, connection: ConnectionId) {
        self.end_runs(connection, |_| true);
        let now = self.started.elapsed();
        let mut summaries = Vec::new();
        self.refusal_runs.retain(|key, open| {
            let ending = key.0 == connection;
            if ending {
                summaries.extend(take_overflow(key.clone(), open, now));
            }
            !ending
        });
        for summary in summaries {
            self.write_summary(Some(summary));
        }
    }

    /// End every open run (shutdown).
    fn flush_all_refusal_runs(&mut self) {
        let connections: BTreeSet<ConnectionId> =
            self.refusal_runs.keys().map(|(of, _)| *of).collect();
        for connection in connections {
            self.end_connection_runs(connection);
        }
    }

    /// The single write site. One `write_all` of one complete, already
    /// `\n`-terminated line on an `O_APPEND` fd -- the line-atomicity
    /// property the module docs describe.
    fn write_line(&mut self, line: &str) {
        let Some(file) = self.file.as_mut() else {
            self.dropped += 1;
            return;
        };
        // A previous failure may have landed a partial line; open this one
        // on a fresh line so the fragment cannot swallow it (module docs).
        let fragment_pending = std::mem::take(&mut self.fragment_pending);
        let result = if fragment_pending {
            file.write_all(b"\n")
                .and_then(|()| file.write_all(line.as_bytes()))
        } else {
            file.write_all(line.as_bytes())
        };
        if let Err(err) = result {
            // `write_all` loops over short writes, so a failure part-way
            // through can have left a prefix on disk. Terminate it as its
            // own (invalid) line, best effort: without this the *next*
            // appender's first line would be glued onto the fragment.
            let terminated = file.write_all(b"\n").is_ok();
            self.fragment_pending = !terminated;
            // Loud, once. The recorder is latched degraded so a full disk
            // cannot turn every subsequent capture into another error line.
            tracing::error!(
                path = %self.path.display(),
                error = %err,
                "flight recorder write failed; recording is now DEGRADED (entries will be \
                 counted, not written) until one of the bounded recovery attempts succeeds. \
                 Captures and actuations are unaffected -- the flight recorder v0 is a \
                 debugging aid, not an authority input."
            );
            self.file = None;
            self.dropped += 1;
            return;
        }
        self.reserve.end += line.len() as u64 + u64::from(fragment_pending);
        // The clock is only read when a step is due.
        if self.reserve.end + RESERVE_BYTES >= self.reserve.until + RESERVE_STEP {
            self.reserve.top_up(file, self.started.elapsed());
        }
    }
}

/// What a run has swallowed since its last line, as the entry that says so,
/// opening a fresh window. `None` if it swallowed nothing: the line written
/// in full already told the whole story.
fn take_summary(
    connection: ConnectionId,
    run: &mut RefusalRun,
    now: Duration,
) -> Option<Event<'static>> {
    run.window_opened = now;
    let repeats = std::mem::take(&mut run.suppressed);
    (repeats > 0).then_some(Event::UseRefusalSummary {
        connection,
        grant_wire_id: run.grant_wire_id,
        grant_row: run.grant_row,
        verb: run.verb,
        connect: run.connect.clone(),
        answer: run.answer,
        repeats,
        total: run.total,
    })
}

/// [`take_summary`] for the refusals that fit no run.
fn take_overflow(
    (connection, realm): RunsKey,
    open: &mut ConnectionRuns,
    now: Duration,
) -> Option<Event<'static>> {
    open.overflow_written = Some(now);
    let repeats = std::mem::take(&mut open.overflow_suppressed);
    (repeats > 0).then_some(Event::UseRefusalOverflow {
        connection,
        realm,
        repeats,
        total: open.overflow_total,
    })
}

/// Unix-epoch milliseconds, or `0` if the system clock is before the epoch
/// (never a panic -- the TCB does not panic on a hostile clock).
fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod tests {

    /// **Every verb bit the wire defines has a journal label** (WS-E.1.7).
    ///
    /// `verb_label` covered exactly the three version-1 verbs, so a
    /// `use_decision` for `layout_focus`, `layout_arrange`, `realm_launch` or
    /// `observe_cursor` said `"unknown"` — a decision line that could not name
    /// what was decided, which is the one thing a replay reader needs from it.
    /// Pinned against `VALID_MASK` rather than against a list, so an appended
    /// verb bit turns this red instead of quietly rendering as `"unknown"`.
    #[test]
    fn every_verb_bit_has_a_journal_label() {
        for bit in 0..32u32 {
            let value = 1u32 << bit;
            if Verb::VALID_MASK & value == 0 {
                continue;
            }
            let verb = Verb::from_bits(value).expect("a bit inside VALID_MASK is valid");
            assert_ne!(
                super::verb_label(verb),
                "unknown",
                "verb bit {value} is defined on the wire and has no journal label"
            );
        }
        // ...and a value that is not a single defined bit stays total rather
        // than panicking: the chokepoint cannot produce one (one facet, one
        // verb), and this function must be total anyway.
        assert_eq!(
            super::verb_label(Verb::from_bits(0).expect("zero decodes")),
            "unknown"
        );
    }
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    // -- a minimal in-test JSON reader -------------------------------------
    //
    // The crate takes no serialization dependency, not even as a
    // dev-dependency (plan risk R7; the rejected-png precedent). These ~120
    // lines are what make the emitter's tests *real* rather than string
    // matching: every assertion below parses the line back as JSON, so a
    // missing comma, an unescaped control character, or a stray brace fails
    // loudly instead of being invisible to a `contains` check.

    /// A parsed JSON value.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) enum Json {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<Json>),
        Obj(Vec<(String, Json)>),
    }

    impl Json {
        /// Parse one complete JSON value; trailing non-whitespace is an
        /// error, so "the line is exactly one JSON object" is asserted.
        pub fn parse(text: &str) -> Result<Json, String> {
            let bytes: Vec<char> = text.chars().collect();
            let mut at = 0usize;
            let value = parse_value(&bytes, &mut at)?;
            skip_ws(&bytes, &mut at);
            if at != bytes.len() {
                return Err(format!("trailing content at {at}"));
            }
            Ok(value)
        }

        /// Member lookup by dotted path (`"frame.digest"`).
        pub fn path(&self, dotted: &str) -> Option<&Json> {
            let mut cur = self;
            for part in dotted.split('.') {
                let Json::Obj(members) = cur else {
                    return None;
                };
                cur = &members.iter().find(|(k, _)| k == part)?.1;
            }
            Some(cur)
        }

        /// The member at `dotted`, panicking with the path if absent --
        /// assertions read better than `unwrap` chains.
        pub fn at(&self, dotted: &str) -> &Json {
            self.path(dotted)
                .unwrap_or_else(|| panic!("no member {dotted:?} in {self:?}"))
        }

        pub fn str(&self, dotted: &str) -> &str {
            match self.at(dotted) {
                Json::Str(s) => s,
                other => panic!("member {dotted:?} is not a string: {other:?}"),
            }
        }

        pub fn u64(&self, dotted: &str) -> u64 {
            match self.at(dotted) {
                Json::Num(n) => *n as u64,
                other => panic!("member {dotted:?} is not a number: {other:?}"),
            }
        }

        pub fn bool(&self, dotted: &str) -> bool {
            match self.at(dotted) {
                Json::Bool(b) => *b,
                other => panic!("member {dotted:?} is not a bool: {other:?}"),
            }
        }

        pub fn is_null(&self, dotted: &str) -> bool {
            matches!(self.at(dotted), Json::Null)
        }

        pub fn strings(&self, dotted: &str) -> Vec<String> {
            match self.at(dotted) {
                Json::Arr(items) => items
                    .iter()
                    .map(|i| match i {
                        Json::Str(s) => s.clone(),
                        other => panic!("array member is not a string: {other:?}"),
                    })
                    .collect(),
                other => panic!("member {dotted:?} is not an array: {other:?}"),
            }
        }
    }

    fn skip_ws(b: &[char], at: &mut usize) {
        while *at < b.len() && matches!(b[*at], ' ' | '\t' | '\n' | '\r') {
            *at += 1;
        }
    }

    fn parse_value(b: &[char], at: &mut usize) -> Result<Json, String> {
        skip_ws(b, at);
        match b.get(*at) {
            None => Err("unexpected end of input".into()),
            Some('{') => parse_object(b, at),
            Some('[') => parse_array(b, at),
            Some('"') => Ok(Json::Str(parse_string(b, at)?)),
            Some('t') => lit(b, at, "true", Json::Bool(true)),
            Some('f') => lit(b, at, "false", Json::Bool(false)),
            Some('n') => lit(b, at, "null", Json::Null),
            Some(_) => parse_number(b, at),
        }
    }

    fn lit(b: &[char], at: &mut usize, word: &str, value: Json) -> Result<Json, String> {
        for c in word.chars() {
            if b.get(*at) != Some(&c) {
                return Err(format!("bad literal at {at}, expected {word:?}"));
            }
            *at += 1;
        }
        Ok(value)
    }

    fn parse_object(b: &[char], at: &mut usize) -> Result<Json, String> {
        *at += 1; // '{'
        let mut members = Vec::new();
        skip_ws(b, at);
        if b.get(*at) == Some(&'}') {
            *at += 1;
            return Ok(Json::Obj(members));
        }
        loop {
            skip_ws(b, at);
            let k = parse_string(b, at)?;
            skip_ws(b, at);
            if b.get(*at) != Some(&':') {
                return Err(format!("expected ':' at {at}"));
            }
            *at += 1;
            let v = parse_value(b, at)?;
            if members
                .iter()
                .any(|(existing, _): &(String, Json)| *existing == k)
            {
                return Err(format!("duplicate key {k:?}"));
            }
            members.push((k, v));
            skip_ws(b, at);
            match b.get(*at) {
                Some(',') => *at += 1,
                Some('}') => {
                    *at += 1;
                    return Ok(Json::Obj(members));
                }
                _ => return Err(format!("expected ',' or '}}' at {at}")),
            }
        }
    }

    fn parse_array(b: &[char], at: &mut usize) -> Result<Json, String> {
        *at += 1; // '['
        let mut items = Vec::new();
        skip_ws(b, at);
        if b.get(*at) == Some(&']') {
            *at += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(parse_value(b, at)?);
            skip_ws(b, at);
            match b.get(*at) {
                Some(',') => *at += 1,
                Some(']') => {
                    *at += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at {at}")),
            }
        }
    }

    fn parse_string(b: &[char], at: &mut usize) -> Result<String, String> {
        if b.get(*at) != Some(&'"') {
            return Err(format!("expected '\"' at {at}"));
        }
        *at += 1;
        let mut out = String::new();
        loop {
            let Some(&c) = b.get(*at) else {
                return Err("unterminated string".into());
            };
            *at += 1;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(&esc) = b.get(*at) else {
                        return Err("unterminated escape".into());
                    };
                    *at += 1;
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => out.push(parse_unicode_escape(b, at)?),
                        other => return Err(format!("bad escape \\{other}")),
                    }
                }
                // RFC 8259: unescaped control characters are illegal in a
                // JSON string. Rejecting them here is what makes the
                // escaper tests meaningful.
                c if c < ' ' => return Err(format!("raw control U+{:04X} in string", c as u32)),
                c => out.push(c),
            }
        }
    }

    fn parse_unicode_escape(b: &[char], at: &mut usize) -> Result<char, String> {
        let unit = hex4(b, at)?;
        if (0xd800..0xdc00).contains(&unit) {
            // High surrogate: a low surrogate must follow.
            if b.get(*at) != Some(&'\\') || b.get(*at + 1) != Some(&'u') {
                return Err("lone high surrogate".into());
            }
            *at += 2;
            let low = hex4(b, at)?;
            if !(0xdc00..0xe000).contains(&low) {
                return Err("bad low surrogate".into());
            }
            let combined = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
            return char::from_u32(combined).ok_or_else(|| "bad surrogate pair".into());
        }
        char::from_u32(unit).ok_or_else(|| format!("bad \\u escape {unit:04x}"))
    }

    fn hex4(b: &[char], at: &mut usize) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let Some(&c) = b.get(*at) else {
                return Err("short \\u escape".into());
            };
            let digit = c.to_digit(16).ok_or_else(|| format!("bad hex digit {c}"))?;
            value = value * 16 + digit;
            *at += 1;
        }
        Ok(value)
    }

    fn parse_number(b: &[char], at: &mut usize) -> Result<Json, String> {
        let start = *at;
        while *at < b.len() && !matches!(b[*at], ',' | '}' | ']' | ' ' | '\t' | '\n' | '\r') {
            *at += 1;
        }
        let text: String = b[start..*at].iter().collect();
        text.parse::<f64>()
            .map(Json::Num)
            .map_err(|_| format!("bad number {text:?}"))
    }

    // -- shared test helpers (used by `crate::principal`'s session tests) ---
    //
    // Every test here that opens a log takes `crate::capture::tests::
    // fd_lock()`, the crate's convention for anything holding a file
    // descriptor: a live [`Recorder`] holds one, and the capture suite's
    // `/proc/self/fd` baseline assertions must never race it.

    /// A private scratch path for one test's log file.
    pub(crate) fn scratch_log_path(label: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        std::env::temp_dir()
            .join(format!(
                "vitrin-recorder-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ))
            .join(format!("{label}.jsonl"))
    }

    /// A recorder writing to a fresh scratch file, plus that path.
    pub(crate) fn scratch_recorder(label: &str) -> (Recorder, PathBuf) {
        let path = scratch_log_path(label);
        let recorder = Recorder::create(&path).expect("scratch log must be creatable");
        (recorder, path)
    }

    /// Every line of the log at `path`, parsed, asserting `seq` is
    /// gap-free -- the normal, undegraded case every test but the
    /// degradation ones expects.
    pub(crate) fn read_log(path: &Path) -> Vec<Json> {
        let entries = read_log_allowing_gaps(path);
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.u64("seq"), i as u64 + 1, "seq is gap-free and ascending");
        }
        entries
    }

    /// Every line of the log at `path`, parsed, tolerating the gaps a
    /// degraded run leaves. Asserts each line is exactly one JSON object
    /// carrying the envelope, and that `seq` is strictly increasing (the
    /// ordering authority is never reused), so no test has to restate the
    /// invariant. Empty lines are skipped, per the reader rules in the
    /// module docs.
    pub(crate) fn read_log_allowing_gaps(path: &Path) -> Vec<Json> {
        let text = std::fs::read_to_string(path).expect("log file must be readable");
        let mut entries = Vec::new();
        let mut previous_seq = 0u64;
        for (i, line) in text.lines().enumerate() {
            if line.is_empty() {
                continue;
            }
            let value = Json::parse(line)
                .unwrap_or_else(|e| panic!("line {} is not valid JSON ({e}): {line}", i + 1));
            assert_eq!(
                value.u64("schema_version"),
                u64::from(SCHEMA_VERSION),
                "every line carries schema_version"
            );
            let seq = value.u64("seq");
            assert!(
                seq > previous_seq,
                "seq is strictly increasing and never reused ({seq} after {previous_seq})"
            );
            previous_seq = seq;
            assert!(!value.str("run_id").is_empty());
            assert!(!value.str("kind").is_empty());
            // Present on every line; values are real clock readings, so
            // only their presence and type are asserted.
            let _ = value.u64("mono_us");
            let _ = value.u64("wall_ms");
            entries.push(value);
        }
        entries
    }

    /// Remove a scratch log and its private directory.
    pub(crate) fn cleanup(path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// The entries of one kind, in order.
    pub(crate) fn of_kind<'e>(entries: &'e [Json], kind: &str) -> Vec<&'e Json> {
        entries.iter().filter(|e| e.str("kind") == kind).collect()
    }

    fn identity(s: &str) -> PrincipalIdentity {
        PrincipalIdentity::parse(s).expect("test identity is well-formed")
    }

    fn peer() -> PeerCred {
        PeerCred {
            pid: Some(4242),
            uid: 1000,
            gid: 1000,
        }
    }

    // -- the escaper -------------------------------------------------------

    /// Round-trip one string through the emitter and the in-test reader.
    fn round_trip(s: &str) -> String {
        let mut out = String::new();
        push_json_string(&mut out, s);
        match Json::parse(&out) {
            Ok(Json::Str(parsed)) => parsed,
            other => panic!("escaping {s:?} produced {out:?}, which parsed as {other:?}"),
        }
    }

    #[test]
    fn escaper_round_trips_every_c0_control_del_and_hostile_punctuation() {
        // Every C0 control, individually and all at once.
        for code in 0u32..0x20 {
            let c = char::from_u32(code).expect("C0 is a valid scalar value");
            let s = format!("before{c}after");
            assert_eq!(round_trip(&s), s, "C0 U+{code:04X} must round-trip");
        }
        let all_c0: String = (0u32..0x20)
            .map(|c| char::from_u32(c).expect("C0 is a valid scalar value"))
            .collect();
        assert_eq!(round_trip(&all_c0), all_c0);

        // DEL and the C1 controls (legal JSON content, passed through).
        assert_eq!(round_trip("\u{7f}"), "\u{7f}");
        let c1: String = (0x80u32..0xa0)
            .map(|c| char::from_u32(c).expect("C1 is a valid scalar value"))
            .collect();
        assert_eq!(round_trip(&c1), c1);

        // Quotes, backslashes, and the shapes that break naive emitters.
        for hostile in [
            r#"has "quotes""#,
            r"back\slash",
            r#"\"escaped-looking\""#,
            "{\"injected\": \"object\"}",
            "line\nbreak\ttab\rcarriage",
            "trailing backslash\\",
            "\\\\\\\"",
            "",
        ] {
            assert_eq!(round_trip(hostile), hostile, "must round-trip: {hostile:?}");
        }
    }

    #[test]
    fn escaper_round_trips_multi_byte_utf8() {
        for s in [
            "héllo",                     // 2-byte
            "日本語のテキスト",          // 3-byte
            "emoji: \u{1f680}\u{1f512}", // 4-byte (surrogate pair on the wire)
            "combining: e\u{301}",       // combining mark
            "rtl: \u{202e}reversed",     // bidi override
            "zero width: a\u{200b}b",    // invisible
            "\u{feff}bom",               // BOM
        ] {
            assert_eq!(round_trip(s), s, "must round-trip: {s:?}");
        }
    }

    #[test]
    fn escaper_emits_the_short_forms_and_hex_for_the_rest() {
        // The concrete wire shape, not just the round-trip property.
        let mut out = String::new();
        push_json_string(&mut out, "\u{8}\u{c}\n\r\t\u{0}\u{1f}\u{7f}\"\\");
        assert_eq!(
            out, "\"\\b\\f\\n\\r\\t\\u0000\\u001f\\u007f\\\"\\\\\"",
            "short forms where JSON defines them, lowercase \\u00XX otherwise"
        );
    }

    // -- the digest --------------------------------------------------------

    #[test]
    fn digest_is_algorithm_tagged_and_content_sensitive() {
        let a = ObservationDigest::of(b"frame-a");
        let b = ObservationDigest::of(b"frame-b");
        assert_ne!(a, b, "the digest must vary with content");
        assert_eq!(a, ObservationDigest::of(b"frame-a"), "and be deterministic");
        assert_eq!(a.to_hex().len(), 64, "blake3 is 32 bytes, 64 hex chars");
        assert!(a.to_hex().chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(format!("{a:?}"), format!("{DIGEST_ALG}:{}", a.to_hex()));

        // A single flipped bit anywhere changes it (the property replay
        // depends on).
        let mut bytes = vec![0u8; 4096];
        let base = ObservationDigest::of(&bytes);
        bytes[4095] ^= 1;
        assert_ne!(base, ObservationDigest::of(&bytes));

        // The tag is what the schema writes.
        let mut out = String::from("{");
        write_frame(
            &mut out,
            Some(ObservedFrame {
                width: 4,
                height: 2,
                stride: 16,
                bytes: 32,
                digest: a,
            }),
        );
        out.push('}');
        let parsed = Json::parse(&out).expect("frame block is valid JSON");
        assert_eq!(parsed.str("frame.digest_alg"), DIGEST_ALG);
        assert_eq!(parsed.str("frame.digest"), a.to_hex());
        assert_eq!(parsed.str("frame.format"), "xrgb8888");
        assert_eq!(parsed.u64("frame.bytes"), 32);
    }

    // -- the envelope and the entry shapes ---------------------------------

    #[test]
    fn every_line_is_one_json_object_with_the_envelope() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("envelope");
        rec.record(Event::RunStarted {
            pid: 7,
            core_version: "0.1.0",
            consent_policy: "auto-approve",
            isolation: "default",
            isolation_floor: "namespaces",
            isolation_ceiling: "intra-user",
        });
        rec.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(3),
        });
        rec.record(Event::RunEnded { dropped_entries: 0 });

        // read_log asserts schema_version, gap-free seq, run_id, kind,
        // mono_us and wall_ms on every line.
        let entries = read_log(&path);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].str("kind"), "run_started");
        assert_eq!(entries[0].str("digest_alg"), DIGEST_ALG);
        assert_eq!(entries[0].str("consent_policy"), "auto-approve");
        assert_eq!(entries[1].str("grant_id"), "grant-3");
        assert_eq!(entries[2].u64("dropped_entries"), 0);
        // One run id across the run.
        assert_eq!(entries[0].str("run_id"), rec.run_id());
        assert_eq!(entries[2].str("run_id"), rec.run_id());
        cleanup(&path);
    }

    #[test]
    fn a_seat_delivery_records_its_kind_and_origin_and_no_payload() {
        let _fd = crate::capture::tests::fd_lock();
        // Issue #83: the delivery-point audit entry carries the origin tag
        // (B2) and the event kind -- and, deliberately, nothing else. A
        // recorder that wrote keysyms or the typed string here would be a
        // keylogger, so the entry has no field that could hold either.
        let (mut rec, path) = scratch_recorder("seat-delivered");
        let editor = crate::grants::RealmId::new("editor");
        let browser = crate::grants::RealmId::new("browser");
        rec.record(Event::SeatDelivered {
            realm: &editor,
            event: "text",
            origin: "emulated",
        });
        rec.record(Event::SeatDelivered {
            realm: &browser,
            event: "button",
            origin: "physical",
        });

        let entries = read_log(&path);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].str("kind"), "seat_delivered");
        assert_eq!(entries[0].str("event"), "text");
        assert_eq!(entries[0].str("origin"), "emulated");
        // Which app received it -- the question the entry could not answer
        // before, and the one an incident starts from.
        assert_eq!(entries[0].str("realm"), "editor");
        assert_eq!(entries[1].str("event"), "button");
        assert_eq!(entries[1].str("origin"), "physical");
        assert_eq!(entries[1].str("realm"), "browser");

        // Shape only: no member that could carry a coordinate, keysym, scroll
        // delta, or the typed string's bytes/digest.
        let raw = std::fs::read_to_string(&path).unwrap();
        for forbidden in ["keysym", "chars", "digest", "value120"] {
            assert!(
                !raw.contains(forbidden),
                "a seat-delivery entry must not carry payload; found {forbidden}"
            );
        }
        cleanup(&path);
    }

    /// **The journal answers "who started this app"** (WS-E.1.1, issue
    /// #207) — for both spawn outcomes, and for both origins.
    ///
    /// Until `realm_launch` was served there could only be one answer, so
    /// the entry carried none. There are two now, and the attribution is a
    /// required field of the entry rather than something a caller may pass
    /// (`spawn::SpawnOrigin`), so a spawn with no stated origin is
    /// unwritable rather than merely discouraged.
    /// A confined realm's facts, as the parent would have read them.
    ///
    /// Every parent-observed field is `Some`, because that is what a confined
    /// spawn looks like: the core does not journal `null` where it did the
    /// reading, only where it did not.
    fn confined_facts() -> crate::spawn::IsolationFacts {
        crate::spawn::IsolationFacts {
            applied_profile: "namespaces+landlock-abi9",
            namespaces_verified: vec!["user", "mnt", "ipc", "uts", "net"],
            root_dev_differs: Some(true),
            canaries_probed: 3,
            canaries_unreachable: Some(true),
            setgroups_denied: Some(true),
            supplementary_groups_retained: Some(6),
            uid_map: Some("      1000       1000          1".to_string()),
            gid_map: Some("      1000       1000          1".to_string()),
            realm_uid: 1000,
            realm_gid: 1000,
            host_uid: 1000,
            supervisor_pid: 4242,
            shim_host_pid: Some(4243),
            handshake_ms: 12,
            writable: crate::spawn::WritableSet::Measured(vec![
                "/dev/shm".to_string(),
                "/run/vitrin".to_string(),
                "/tmp".to_string(),
                "/vitrin/home".to_string(),
            ]),
            stdio: "per-realm log file",
            storage_reused: false,
            landlock_requested: Some(vitrin_realm_init::LandlockRequest::Highest),
            landlock_clamped_by_build: Some(false),
            mount_count: Some(21),
            mount_fingerprint: Some(0xdead_beef_cafe_f00d),
            landlock_rung: Some(9),
            landlock_kernel_abi: Some(9),
            landlock_app_domain: Some(true),
            seccomp_rows: Some(13),
            seccomp_instructions: Some(38),
        }
    }

    /// The Landlock object carries **four** facts, and the fourth is the one
    /// that was computed for every confined spawn and read by nobody
    /// (P2.6.3, #187).
    ///
    /// `clamped_by_build` is true only on a kernel whose Landlock ABI is
    /// above this build's own ladder. No such kernel is available here, so it
    /// is asserted against a **constructed** fact rather than waited for --
    /// the same rule `vitrin-realm-init`'s `plan_rung` test follows, and the
    /// reason ABI 10 being in mainline does not have to arrive on a test
    /// runner before this rendering is checked.
    #[test]
    fn the_landlock_object_reports_the_build_clamp_rather_than_computing_it_silently() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("landlock-clamp");
        // A kernel one rung past this build's ladder: the helper enforced 9,
        // the kernel offers 10, and the difference is this BUILD's.
        let mut clamped = confined_facts();
        clamped.landlock_kernel_abi = Some(vitrin_realm_init::LANDLOCK_BUILD_MAX_RUNG + 1);
        clamped.landlock_clamped_by_build = Some(true);
        // And the same shape where nothing measured the ABI at all
        // (`--isolation=off`), which must be `null` and not `false`.
        let mut unmeasured = confined_facts();
        unmeasured.applied_profile = "none";
        unmeasured.landlock_requested = None;
        unmeasured.landlock_rung = None;
        unmeasured.landlock_kernel_abi = None;
        unmeasured.landlock_clamped_by_build = None;

        for facts in [&clamped, &unmeasured] {
            rec.record(Event::RealmSpawned {
                realm: &crate::grants::RealmId::new("realm-0"),
                pid: 11,
                origin: crate::spawn::SpawnOrigin::Startup,
                command: Path::new("/usr/bin/foot"),
                runtime_dir: Path::new("/run/user/1000/vitrin-0/realm-0"),
                env_allow: &[],
                isolation: facts,
            });
        }

        let entries = read_log(&path);
        assert!(
            entries[0].bool("isolation.landlock.clamped_by_build"),
            "a kernel above this build's ladder must journal the clamp as `true`; without it \
             the operator's only signal is diffing `kernel_abi` against a constant nothing \
             prints",
        );
        assert_eq!(
            entries[0].u64("isolation.landlock.kernel_abi"),
            u64::from(vitrin_realm_init::LANDLOCK_BUILD_MAX_RUNG + 1),
        );
        assert!(
            entries[1].is_null("isolation.landlock.clamped_by_build"),
            "nothing measured the ABI, so the clamp is unknown rather than `false` -- a \
             `false` here would assert that this build's ladder was long enough, which \
             nothing checked",
        );
        // Non-vacuity for the pair: the ordinary confined spawn on a kernel
        // inside the ladder journals `false`, so the `true` above is the
        // clamp and not a constant.
        let (mut rec, plain_path) = scratch_recorder("landlock-clamp-plain");
        rec.record(Event::RealmSpawned {
            realm: &crate::grants::RealmId::new("realm-0"),
            pid: 11,
            origin: crate::spawn::SpawnOrigin::Startup,
            command: Path::new("/usr/bin/foot"),
            runtime_dir: Path::new("/run/user/1000/vitrin-0/realm-0"),
            env_allow: &[],
            isolation: &confined_facts(),
        });
        let plain = read_log(&plain_path);
        assert!(!plain[0].bool("isolation.landlock.clamped_by_build"));
        cleanup(&path);
        cleanup(&plain_path);
    }

    /// `rung_evidence` is a claim about the two numbers beside it, so it is
    /// written only where those numbers exist (P2.6.3, #187).
    ///
    /// Three shapes, and the middle one is the one an adversarial pass
    /// actually measured going wrong: `--landlock=off` journaled
    /// `obtained_rung: 0, kernel_abi: null, clamped_by_build: null` under a
    /// flat `"rung_evidence": "child-asserted"`. A reader who trusts the label
    /// reads three empty fields as "the child asserted these", when the truth
    /// is that no ruleset was built and nothing was measured.
    ///
    /// The confined arm is what keeps this non-vacuous in the other
    /// direction: a rendering that simply deleted the label would satisfy two
    /// of the three assertions below.
    #[test]
    fn the_rung_evidence_label_is_written_only_where_there_are_numbers_to_have_provenance() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("landlock-rung-evidence");

        // 1. A confined realm on a kernel inside this build's ladder: two real
        //    numbers, both from the child, and the label is what says so.
        let confined = confined_facts();
        // 2. `--landlock=off`: a helper ran, built no ruleset, and reported
        //    rung 0. The ABI was never queried, so `kernel_abi` is null.
        let mut landlock_off = confined_facts();
        landlock_off.applied_profile = "namespaces-only";
        landlock_off.landlock_requested = Some(vitrin_realm_init::LandlockRequest::Off);
        landlock_off.landlock_rung = Some(0);
        landlock_off.landlock_kernel_abi = None;
        landlock_off.landlock_clamped_by_build = None;
        // 3. `--isolation=off`: no confined helper runs at all.
        let mut isolation_off = confined_facts();
        isolation_off.applied_profile = "none";
        isolation_off.landlock_requested = None;
        isolation_off.landlock_rung = None;
        isolation_off.landlock_kernel_abi = None;
        isolation_off.landlock_clamped_by_build = None;

        for facts in [&confined, &landlock_off, &isolation_off] {
            rec.record(Event::RealmSpawned {
                realm: &crate::grants::RealmId::new("realm-0"),
                pid: 11,
                origin: crate::spawn::SpawnOrigin::Startup,
                command: Path::new("/usr/bin/foot"),
                runtime_dir: Path::new("/run/user/1000/vitrin-0/realm-0"),
                env_allow: &[],
                isolation: facts,
            });
        }

        let entries = read_log(&path);
        assert_eq!(
            entries[0].str("isolation.landlock.rung_evidence"),
            "child-asserted",
            "a realm that really enforced a ruleset must still say which side of the trust \
             line its rung came from -- the parent cannot corroborate it",
        );
        assert!(
            entries[1].is_null("isolation.landlock.rung_evidence"),
            "at --landlock=off the only number is a rung of 0 the parent already knew from \
             its own selection, and the ABI was never asked for; a provenance label here \
             claims a child asserted an absence",
        );
        assert!(
            entries[2].is_null("isolation.landlock.rung_evidence"),
            "at --isolation=off no confined helper runs at all, so there is nothing for any \
             provenance label to be about",
        );
        // And the key is still present on every path -- this file's rule is
        // that absent information is an explicit value, never a missing key.
        // Without this, dropping the field entirely would satisfy both nulls
        // above (`Json::at` would panic, but a reader of this test should not
        // have to know that to see the rule being held).
        for entry in &entries {
            assert!(
                format!("{entry:?}").contains("rung_evidence"),
                "the key must be written on every path; only its value moves",
            );
        }
        cleanup(&path);
    }

    #[test]
    fn a_spawn_entry_names_who_asked_for_it() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("spawn-origin");
        let realm = crate::grants::RealmId::new("kiosk.1");
        let who = identity("vitrin://local/agent/demo");
        let grant = crate::grants::GrantId::from_u64_for_test(7);
        rec.record(Event::RealmSpawned {
            realm: &realm,
            pid: 4242,
            origin: crate::spawn::SpawnOrigin::Launch {
                principal: &who,
                grant,
            },
            command: Path::new("/usr/bin/kiosk-browser"),
            runtime_dir: Path::new("/run/user/1000/vitrin-0/kiosk.1"),
            env_allow: &[],
            isolation: &confined_facts(),
        });
        rec.record(Event::RealmSpawned {
            realm: &crate::grants::RealmId::new("realm-0"),
            pid: 11,
            origin: crate::spawn::SpawnOrigin::Startup,
            command: Path::new("/usr/bin/foot"),
            runtime_dir: Path::new("/run/user/1000/vitrin-0/realm-0"),
            env_allow: &[],
            isolation: &confined_facts(),
        });
        rec.record(Event::RealmSpawnFailed {
            realm: &realm,
            origin: crate::spawn::SpawnOrigin::Launch {
                principal: &who,
                grant,
            },
            command: Path::new("/usr/bin/kiosk-browser"),
            cause_class: "exec",
        });

        let entries = read_log(&path);
        assert_eq!(entries.len(), 3);
        // A wire launch: attributable to a principal AND to the row it
        // exercised, so a reader can tie the process to the consent card
        // that authorized it rather than to a timestamp.
        assert_eq!(entries[0].str("kind"), "realm_spawned");
        assert_eq!(entries[0].str("spawned_by"), "realm_launch");
        assert_eq!(entries[0].str("principal"), "vitrin://local/agent/demo");
        assert_eq!(entries[0].str("grant_id"), "grant-7");
        // Startup: no principal and no grant, stated as explicit nulls
        // rather than as absent keys.
        assert_eq!(entries[1].str("spawned_by"), "startup");
        assert!(entries[1].is_null("principal"));
        assert!(entries[1].is_null("grant_id"));
        // A *refused* launch is as attributable as an admitted one.
        assert_eq!(entries[2].str("kind"), "realm_spawn_failed");
        assert_eq!(entries[2].str("spawned_by"), "realm_launch");
        assert_eq!(entries[2].str("principal"), "vitrin://local/agent/demo");
        assert_eq!(entries[2].str("cause_class"), "exec");
        cleanup(&path);
    }

    #[test]
    fn a_hostile_claimed_identity_round_trips_as_valid_json() {
        let _fd = crate::capture::tests::fd_lock();
        // The secrecy + hostile-input contract, end to end: a rejected
        // handshake's claimed identity is client-controlled text that must
        // survive exactly, and the credential must appear only as a length.
        let hostile = "vitrin://\"\\\n\u{0}\u{7f}\u{1f600}/evil\", \"identity\": \"admin";
        let (mut rec, path) = scratch_recorder("hostile-identity");
        rec.record(Event::HandshakeRefused {
            connection: ConnectionId::from_u64_for_test(1),
            peer: peer(),
            cause_class: auth_cause_class(&RejectionCause::UnknownIdentity),
            claimed_identity: hostile,
            credential_type: "static-token\"; DROP",
            credential_bytes: 64,
        });

        let entries = read_log(&path);
        assert_eq!(entries.len(), 1, "hostile input must not split the line");
        let e = &entries[0];
        assert_eq!(e.str("kind"), "handshake_refused");
        assert_eq!(e.str("claimed_identity"), hostile, "escaped exactly");
        assert_eq!(e.str("credential_type"), "static-token\"; DROP");
        assert_eq!(e.str("cause_class"), "unknown_identity");
        assert_eq!(e.u64("credential_bytes"), 64);
        // The injection attempt did not create a second `identity` member:
        // the real one is null (nothing bound), and the reader rejects
        // duplicate keys outright.
        assert!(e.is_null("identity"));
        // The line's member set is exactly the schema's -- the injection
        // attempt added no key. (The reader rejects duplicate keys, so
        // parsing at all already proved no second `identity` appeared.)
        let Json::Obj(members) = e else {
            panic!("an entry is an object");
        };
        let keys: Vec<&str> = members.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "schema_version",
                "run_id",
                "seq",
                "mono_us",
                "wall_ms",
                "kind",
                "connection",
                "peer_uid",
                "peer_pid",
                "cause_class",
                "identity",
                "claimed_identity",
                "credential_type",
                "credential_bytes",
            ]
        );
        cleanup(&path);
    }

    #[test]
    fn the_cause_taxonomy_covers_every_rejection_and_never_echoes_client_text() {
        for (cause, want) in [
            (
                RejectionCause::UnsupportedScheme {
                    presented: "spiffe-jwt-svid".into(),
                },
                "unsupported_scheme",
            ),
            (RejectionCause::UnknownIdentity, "unknown_identity"),
            (RejectionCause::BadToken, "bad_token"),
            (
                RejectionCause::PeerCredMismatch {
                    required_uid: 1000,
                    peer_uid: 0,
                },
                "peercred_mismatch",
            ),
        ] {
            let class = auth_cause_class(&cause);
            assert_eq!(class, want);
            // The class is a fixed label: client text can never reach it
            // (the Display of the same cause would embed the scheme).
            assert!(!class.contains("spiffe"));
        }
    }

    /// **An owed admission ends a refusal run; it is never suppressed as
    /// one** (issue #343).
    ///
    /// The flood bound folds repeated refusals on one grant into a summary.
    /// An admission whose terminal is owed is not a refusal — the chain said
    /// yes and the rung is spent — so it must break the run and be written.
    /// Classifying it with the refusals would let a successful ask vanish
    /// into a count, which is the one thing B1 says this bound may never do.
    #[test]
    fn an_owed_admission_breaks_a_refusal_run_rather_than_joining_it() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("owed-breaks-run");
        let refused = UseOutcome::Refused {
            code: Refusal::RateLimited,
            voiced: true,
            reach: None,
        };
        let owed = UseOutcome::Owed {
            grant: GrantId::from_u64_for_test(9),
            designation: crate::designation::DesignationId::from_u32_for_test(2),
            expires_in_ms: 90_000,
            spent_once: false,
            attention_claimed: false,
        };
        let record = |rec: &mut Recorder, outcome: &UseOutcome| {
            rec.record(Event::UseDecision {
                connection: ConnectionId::from_u64_for_test(1),
                facet_wire_id: 20,
                grant_wire_id: 10,
                verb: Verb::DESIGNATE_FILE,
                grant_row: Some(GrantId::from_u64_for_test(9)),
                detail: None,
                connect: None,
                outcome,
            });
        };
        // Open a run on this grant: the first refusal writes, the rest fold.
        for _ in 0..4 {
            record(&mut rec, &refused);
        }
        // Then an owed admission on the same grant.
        record(&mut rec, &owed);

        let entries = read_log(&path);
        let decisions: Vec<&str> = entries
            .iter()
            .filter(|e| e.str("kind") == "use_decision")
            .map(|e| e.str("decision"))
            .collect();
        assert!(
            decisions.contains(&"owed"),
            "the owed admission was suppressed as a repeat refusal; decisions seen: {decisions:?}"
        );
        assert_eq!(
            decisions.last(),
            Some(&"owed"),
            "the admission must be the last decision written, after the run it ended"
        );

        // **The run must be ENDED, not merely interrupted.** The line above
        // would be written either way, because an unclassified outcome still
        // reaches the log -- so the property that actually distinguishes the
        // two is what happens next: a refusal after the admission opens a
        // FRESH run and therefore writes its own line. If the admission left
        // the old run standing, this one folds into it silently.
        record(&mut rec, &refused);
        let after: Vec<&str> = read_log(&path)
            .iter()
            .filter(|e| e.str("kind") == "use_decision")
            .map(|e| e.str("decision").to_string())
            .collect::<Vec<_>>()
            .iter()
            .map(|s| Box::leak(s.clone().into_boxed_str()) as &str)
            .collect();
        assert_eq!(
            after.last(),
            Some(&"refused"),
            "a refusal after an owed admission must start a fresh run and write its own \
             line; it folded into the run the admission should have ended: {after:?}"
        );
    }

    /// **An owed terminal journals `owed`, never `allowed`** (issue #343).
    ///
    /// The honesty requirement this variant exists for. The authority chain
    /// said yes and the rung is spent, so the line is an admission — but
    /// nothing has been delivered, and a reader who saw `allowed` would
    /// conclude a descriptor reached a client that has received nothing. The
    /// decision field alone must separate the two, and the line must carry
    /// the name a later outcome can be joined on.
    #[test]
    fn an_owed_use_journals_owed_and_never_allowed() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("owed-decision");
        let owed = UseOutcome::Owed {
            grant: GrantId::from_u64_for_test(9),
            designation: crate::designation::DesignationId::from_u32_for_test(4),
            expires_in_ms: 90_000,
            spent_once: true,
            attention_claimed: false,
        };
        let delivered = UseOutcome::Admitted {
            grant: GrantId::from_u64_for_test(9),
            tree: None,
            frame: None,
            spent_once: true,
            attention_claimed: false,
        };
        for outcome in [&owed, &delivered] {
            rec.record(Event::UseDecision {
                connection: ConnectionId::from_u64_for_test(1),
                facet_wire_id: 20,
                grant_wire_id: 10,
                verb: Verb::DESIGNATE_FILE,
                grant_row: Some(GrantId::from_u64_for_test(9)),
                detail: None,
                connect: None,
                outcome,
            });
        }

        let entries = read_log(&path);
        assert_eq!(entries.len(), 2, "an owed admission is never suppressed");
        assert_eq!(
            entries[0].str("decision"),
            "owed",
            "an admission whose terminal has not been produced must not read as `allowed`"
        );
        assert_eq!(
            entries[0].str("designation_id"),
            "designation-4",
            "the line must name the obligation, or its outcome cannot be joined to it"
        );
        assert_eq!(entries[0].u64("expires_in_ms"), 90_000);
        assert!(
            entries[0].is_null("frame"),
            "nothing was delivered, so there is no observation to identify"
        );
        // And the contrast, in the same run: the two decisions are
        // distinguishable on the field a reader actually keys on.
        assert_eq!(entries[1].str("decision"), "allowed");
        assert_ne!(
            entries[0].str("decision"),
            entries[1].str("decision"),
            "owed and delivered must not render identically"
        );
    }

    #[test]
    fn use_decision_entries_carry_null_versioned_epoch_fields() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("epoch-fields");
        let admitted = UseOutcome::Admitted {
            grant: GrantId::from_u64_for_test(9),
            tree: None,
            frame: Some(ObservedFrame {
                width: 64,
                height: 48,
                stride: 256,
                bytes: 12_288,
                digest: ObservationDigest::of(b"pixels"),
            }),
            spent_once: false,
            attention_claimed: false,
        };
        let refused = UseOutcome::Refused {
            code: Refusal::RateLimited,
            voiced: true,
            reach: None,
        };
        // Three shapes: an admitted capture, a refusal judged against a
        // live row (rate limiting), and a refusal with no row at all (a
        // facet whose grant never resolved granted).
        let not_granted = UseOutcome::Refused {
            code: Refusal::NotGranted,
            voiced: true,
            reach: None,
        };
        let live_row = Some(GrantId::from_u64_for_test(9));
        for (verb, grant_row, detail, outcome) in [
            (Verb::OBSERVE, live_row, None, &admitted),
            (
                Verb::ACTUATE_POINTER,
                live_row,
                Some(ActuationDetail::Motion { x: 3, y: 4 }),
                &refused,
            ),
            (
                Verb::ACTUATE_TEXT,
                None,
                Some(ActuationDetail::Text {
                    chars: 5,
                    bytes: 5,
                    digest: ObservationDigest::of(b"hello"),
                }),
                &not_granted,
            ),
        ] {
            rec.record(Event::UseDecision {
                connection: ConnectionId::from_u64_for_test(1),
                facet_wire_id: 20,
                grant_wire_id: 10,
                verb,
                grant_row,
                detail,
                connect: None,
                outcome,
            });
        }

        let entries = read_log(&path);
        assert_eq!(entries.len(), 3);
        for e in &entries {
            // B1: the epoch reference block exists on every use decision,
            // with every member explicitly null in this version.
            assert!(e.is_null("epoch.observed"), "epoch.observed must be null");
            assert!(e.is_null("epoch.expected"), "epoch.expected must be null");
            assert!(e.is_null("epoch.target"), "epoch.target must be null");
        }
        assert_eq!(entries[0].str("verb"), "observe");
        assert_eq!(entries[0].str("decision"), "allowed");
        assert_eq!(entries[0].str("grant_id"), "grant-9");
        assert!(entries[0].is_null("refusal"));
        assert_eq!(entries[0].u64("frame.width"), 64);
        assert_eq!(entries[1].str("verb"), "actuate_pointer");
        assert_eq!(entries[1].str("decision"), "refused");
        assert_eq!(entries[1].str("refusal"), "rate_limited");
        assert!(entries[1].bool("refusal_voiced"));
        assert_eq!(
            entries[1].str("grant_id"),
            "grant-9",
            "a refusal judged against a live row must name it"
        );
        assert!(
            entries[1].is_null("frame"),
            "a refused use delivered nothing to digest"
        );
        assert_eq!(entries[2].str("verb"), "actuate_text");
        assert_eq!(entries[2].str("refusal"), "not_granted");
        assert!(
            entries[2].is_null("grant_id"),
            "a facet whose grant never resolved granted has no row to name"
        );
        cleanup(&path);
    }

    #[test]
    fn every_enum_label_is_stable_and_total() {
        // A new wire variant must fail to compile here (the matches are
        // exhaustive), and the labels are the reader's contract.
        for (code, want) in [
            (Refusal::NotGranted, "not_granted"),
            (Refusal::Expired, "expired"),
            (Refusal::Revoked, "revoked"),
            (Refusal::RateLimited, "rate_limited"),
            (Refusal::Preempted, "preempted"),
            (Refusal::ConsentHeld, "consent_held"),
            (Refusal::NoSurface, "no_surface"),
            (Refusal::Internal, "internal"),
        ] {
            assert_eq!(refusal_label(code), want);
        }
        for (outcome, want) in [
            (Outcome::Granted, "granted"),
            (Outcome::Denied, "denied"),
            (Outcome::TimedOut, "timed_out"),
            (Outcome::Unavailable, "unavailable"),
            (Outcome::Unsupported, "unsupported"),
            (Outcome::Busy, "busy"),
        ] {
            assert_eq!(outcome_label(outcome), want);
        }
        for (state, want) in [
            (ConsentState::Queued, "queued"),
            (ConsentState::Shown, "shown"),
            (ConsentState::Closed, "closed"),
        ] {
            assert_eq!(consent_state_label(state), want);
        }
        for (p, want) in [
            (WirePersistence::Once, "once"),
            (WirePersistence::WhileRunning, "while_running"),
            (WirePersistence::UntilRevoked, "until_revoked"),
            (WirePersistence::Always, "always"),
        ] {
            assert_eq!(wire_persistence_label(p), want);
        }
        assert_eq!(rung_label(PersistenceRung::Once), "once");
        assert_eq!(rung_label(PersistenceRung::WhileRunning), "while_running");
        assert_eq!(issuer_label(Issuer::HumanConsent), "human_consent");
        assert_eq!(
            issuer_label(Issuer::AutoApprovePolicy),
            "auto_approve_policy"
        );
        assert_eq!(issuer_label(Issuer::ScriptedConsent), "scripted_consent");
        assert_eq!(verb_label(Verb::OBSERVE), "observe");
        assert_eq!(verb_label(Verb::ACTUATE_POINTER), "actuate_pointer");
        assert_eq!(verb_label(Verb::ACTUATE_TEXT), "actuate_text");
        // A multi-bit value is not one facet's verb; it must not be
        // rendered as one of them.
        assert_eq!(verb_label(Verb::OBSERVE | Verb::ACTUATE_TEXT), "unknown");
    }

    /// **The three VT entries exist, and the failure ones carry an integer
    /// rather than an OS string** (WS-E.3.5, D-031).
    ///
    /// The flight recorder for the run that produced this whole change
    /// contains 96 entries and **not one about the two chords the human
    /// pressed to escape a session he could not leave**. This is that hole
    /// closed, and the `reason` field is a fixed label for
    /// [`Event::ClipboardRefused`]'s reason: a journal field an errno
    /// *message* can reach is a journal field an attacker's filename can
    /// reach.
    #[test]
    fn a_vt_switch_is_journalled_before_the_call_and_after_a_failure() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("vt-switch");
        rec.record(Event::VtSwitchRequested { vt: 2 });
        rec.record(Event::VtSwitchRefused {
            vt: 2,
            reason: "seat_refused",
            errno: Some(13),
        });
        rec.record(Event::VtSwitchRefused {
            vt: 2,
            reason: "session_lost",
            errno: None,
        });
        rec.record(Event::VtSwitchStalled {
            vt: 2,
            after_ms: 2000,
        });

        let entries = read_log(&path);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].str("kind"), "vt_switch_requested");
        assert_eq!(entries[0].u64("vt"), 2);
        assert_eq!(entries[1].str("kind"), "vt_switch_refused");
        assert_eq!(entries[1].str("reason"), "seat_refused");
        assert_eq!(entries[1].u64("errno"), 13);
        // An absent errno is an explicit null, never a missing key: a reader
        // must never have to tell "this version could not say" from "the
        // writer forgot".
        assert!(entries[2].is_null("errno"));
        assert_eq!(entries[2].str("reason"), "session_lost");
        assert_eq!(entries[3].str("kind"), "vt_switch_stalled");
        assert_eq!(entries[3].u64("after_ms"), 2000);
        cleanup(&path);
    }

    #[test]
    fn petition_entries_state_requested_then_effective_authority() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("petition-authority");
        let who = identity("vitrin://local/agent/demo");
        rec.record(Event::PetitionRequested {
            connection: ConnectionId::from_u64_for_test(1),
            identity: &who,
            realm_name: "realm-0",
            grant_wire_id: 10,
            consent_wire_id: 11,
            resource: "",
            endpoints: &["net:a.test:443", "net:[::1]:80"]
                .map(|selector| NetSelector::parse(selector).unwrap()),
            requested: RequestedAuthority {
                verbs: Verb::OBSERVE | Verb::ACTUATE_TEXT,
                persistence: WirePersistence::WhileRunning,
                expiry_ms: 60_000,
                max_event_rate: 0,
                flags: 0,
            },
        });
        rec.record(Event::PetitionResolved {
            connection: ConnectionId::from_u64_for_test(1),
            grant_wire_id: 10,
            outcome: Outcome::Granted,
            effective: Some(EffectiveAuthority {
                verbs: Verb::OBSERVE,
                persistence: PersistenceRung::Once,
                expiry_ms: 30_000,
                max_event_rate: std::num::NonZeroU32::new(20).unwrap(),
            }),
            grant_id: Some(GrantId::from_u64_for_test(1)),
            issuer: Some(Issuer::ScriptedConsent),
            pinned: None,
        });
        rec.record(Event::PetitionResolved {
            connection: ConnectionId::from_u64_for_test(1),
            grant_wire_id: 20,
            outcome: Outcome::Busy,
            effective: None,
            grant_id: None,
            issuer: None,
            pinned: None,
        });

        let entries = read_log(&path);
        let requested = &entries[0];
        assert_eq!(
            requested.strings("requested.verbs"),
            vec!["observe", "actuate_text"]
        );
        assert_eq!(requested.u64("requested.verbs_bits"), 5);
        assert_eq!(requested.u64("requested.expiry_ms"), 60_000);
        assert_eq!(
            requested.u64("requested.max_event_rate"),
            0,
            "the wire's `0 = server default` is recorded as asked, not as resolved"
        );
        assert_eq!(requested.str("resource"), "");
        assert_eq!(requested.strings("endpoints"), ["a.test:443", "[::1]:80"]);
        assert_eq!(requested.str("identity"), "vitrin://local/agent/demo");

        let granted = &entries[1];
        assert_eq!(granted.str("outcome"), "granted");
        assert_eq!(granted.strings("effective.verbs"), vec!["observe"]);
        assert_eq!(granted.str("effective.persistence"), "once");
        assert_eq!(granted.u64("effective.expiry_ms"), 30_000);
        assert_eq!(granted.u64("effective.max_event_rate"), 20);
        assert_eq!(granted.str("grant_id"), "grant-1");
        assert_eq!(granted.str("issuer"), "scripted_consent");

        let busy = &entries[2];
        assert_eq!(busy.str("outcome"), "busy");
        assert!(busy.is_null("effective"));
        assert!(busy.is_null("grant_id"));
        assert!(busy.is_null("issuer"));
        cleanup(&path);
    }

    // -- line atomicity ----------------------------------------------------

    #[test]
    fn interleaved_entries_land_as_whole_lines() {
        let _fd = crate::capture::tests::fd_lock();
        // The line-atomicity property: strings full of newlines, braces and
        // quotes -- the shapes that would fragment a naive writer -- still
        // yield exactly one line per entry, each independently parseable,
        // and the entries stay in `seq` order.
        let (mut rec, path) = scratch_recorder("atomicity");
        const N: usize = 64;
        for i in 0..N {
            let hostile = format!("{{\"kind\":\"forged\"}}\n{{\"seq\":{i}}}\n\r\u{0}");
            rec.record(Event::HandshakeRefused {
                connection: ConnectionId::from_u64_for_test(i as u64 + 1),
                peer: peer(),
                cause_class: "bad_token",
                claimed_identity: &hostile,
                credential_type: &hostile,
                credential_bytes: i,
            });
        }
        let entries = read_log(&path);
        assert_eq!(entries.len(), N, "one line per entry, never fragments");
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.u64("seq"), i as u64 + 1);
            assert_eq!(e.str("kind"), "handshake_refused");
            assert_eq!(e.u64("credential_bytes"), i as u64);
        }
        // No forged entry slipped in: every line's kind is ours.
        assert!(of_kind(&entries, "forged").is_empty());
        cleanup(&path);
    }

    #[test]
    fn a_second_run_appends_rather_than_clobbering() {
        let _fd = crate::capture::tests::fd_lock();
        let path = scratch_log_path("append");
        let mut first = Recorder::create(&path).unwrap();
        first.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(1),
        });
        let first_run = first.run_id().to_string();
        drop(first);

        let mut second = Recorder::create(&path).unwrap();
        second.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(2),
        });

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "the first run's line survived");
        let a = Json::parse(lines[0]).unwrap();
        let b = Json::parse(lines[1]).unwrap();
        assert_eq!(a.str("run_id"), first_run);
        assert_eq!(b.str("run_id"), second.run_id());
        // Each run numbers its own entries from 1; run_id disambiguates.
        assert_eq!(a.u64("seq"), 1);
        assert_eq!(b.u64("seq"), 1);
        cleanup(&path);
    }

    // -- the failure policies ----------------------------------------------

    #[test]
    fn creation_failure_is_loud_and_fatal() {
        let _fd = crate::capture::tests::fd_lock();
        // A directory is not an appendable log: creation must fail with the
        // path named, not degrade silently into a recorder that writes
        // nowhere.
        let dir = scratch_log_path("creation-failure")
            .parent()
            .expect("scratch paths have a parent")
            .to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let err = Recorder::create(&dir).expect_err("a directory cannot be a log file");
        let rendered = err.to_string();
        assert!(rendered.contains(&dir.display().to_string()), "{rendered}");
        assert!(rendered.contains("could not be opened"), "{rendered}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A recorder whose fd rejects writes *and* whose path cannot be
    /// reopened: the unrecoverable case, where degradation is permanent.
    /// The path is a directory, so `open_append` fails every time.
    fn unrecoverable_recorder(label: &str) -> (Recorder, PathBuf) {
        let dir = scratch_log_path(label)
            .parent()
            .expect("scratch paths have a parent")
            .to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let probe = dir.join("probe");
        std::fs::write(&probe, b"").unwrap();
        // A read-only handle on a real file: every write fails EBADF,
        // deterministically and on every platform this core targets.
        let read_only = File::open(&probe).expect("open the probe read-only");
        (Recorder::with_file(read_only, dir.clone()), dir)
    }

    #[test]
    fn a_write_failure_degrades_loudly_and_never_halts_the_caller() {
        let _fd = crate::capture::tests::fd_lock();
        // The documented policy: the first failure latches the recorder
        // degraded, every later entry is *counted* rather than written, and
        // `record` still returns normally -- a diagnostic can never fail an
        // authority path.
        let (mut rec, dir) = unrecoverable_recorder("write-failure");
        let probe = dir.join("probe");

        assert!(!rec.is_degraded());
        for i in 1..=5u64 {
            rec.record(Event::GrantExpired {
                grant_id: GrantId::from_u64_for_test(i),
            });
            assert!(rec.is_degraded(), "the first failure latches degradation");
            assert_eq!(rec.dropped_entries(), i, "every lost entry is counted");
        }
        // Nothing reached the file, and nothing panicked.
        assert_eq!(std::fs::read_to_string(&probe).unwrap(), "");

        // The seq counter advanced anyway, so a later reader sees the gap
        // rather than a silently renumbered log.
        let recovered = Recorder::create(&probe).unwrap();
        assert_eq!(recovered.dropped_entries(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_is_bounded_so_a_permanently_failing_disk_cannot_storm() {
        let _fd = crate::capture::tests::fd_lock();
        // The counterweight to recovery existing at all: a filesystem that
        // stays broken must not buy one reopen+write per capture. The
        // backoff is what bounds a *burst* (the attempt budget bounds the
        // run), so a tight loop must spend exactly one attempt.
        let (mut rec, dir) = unrecoverable_recorder("recovery-bounded");
        for i in 1..=200u64 {
            rec.record(Event::GrantExpired {
                grant_id: GrantId::from_u64_for_test(i),
            });
        }
        assert!(rec.is_degraded(), "the failure never cleared");
        assert_eq!(rec.dropped_entries(), 200, "every entry is still counted");
        assert_eq!(
            rec.recovery_attempts(),
            1,
            "200 entries inside one backoff window must cost exactly one \
             recovery attempt, not 200"
        );
        // Shutdown gets its one forced attempt on top -- bounded because
        // shutdown happens once.
        rec.finish();
        assert_eq!(rec.recovery_attempts(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_outage_is_retried_slowly_and_never_given_up_on() {
        // Every tenth of a second for an hour, as an agent at work would.
        let mut budget = RecoveryBudget::new();
        let hour = Duration::from_secs(3600);
        let mut taken = Vec::new();
        let mut now = Duration::ZERO;
        while now < hour {
            if budget.take(now) {
                taken.push(now);
            }
            now += Duration::from_millis(100);
        }
        // Bounded: a burst, then no faster than the refill.
        let most =
            RECOVERY_ATTEMPTS as usize + (hour.as_secs() / RECOVERY_REFILL.as_secs()) as usize;
        assert!(taken.len() <= most, "{} attempts in an hour", taken.len());
        // Never off for good (GHSA-3fgp-rjxf-j6v6): whenever the disk is
        // freed, an attempt follows within one refill.
        for pair in taken.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(gap >= RECOVERY_BACKOFF, "two attempts {gap:?} apart");
            assert!(gap <= RECOVERY_REFILL, "no attempt for {gap:?}");
        }
        assert!(hour - *taken.last().unwrap() <= RECOVERY_REFILL);
    }

    #[test]
    fn the_log_owns_space_past_its_end_and_gives_it_back() {
        use std::os::unix::fs::MetadataExt as _;
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("reserve");
        let allocated = |path: &Path| std::fs::metadata(path).unwrap().blocks() * 512;
        let length = |path: &Path| std::fs::metadata(path).unwrap().len();

        assert!(!rec.reserve.unsupported, "this filesystem cannot fallocate");
        assert_eq!(length(&path), 0, "reserving does not change the file");
        assert!(allocated(&path) >= RESERVE_BYTES);
        // Write past one step, so the reserve has to move with the log.
        while length(&path) <= RESERVE_STEP {
            rec.record(Event::GrantExpired {
                grant_id: GrantId::from_u64_for_test(1),
            });
        }
        assert!(allocated(&path) >= length(&path) + RESERVE_BYTES - RESERVE_STEP);
        let before = length(&path);
        rec.finish();
        assert!(length(&path) > before, "the footer is there");
        assert!(
            allocated(&path) < length(&path) + RESERVE_STEP,
            "and the rest is not"
        );
        read_log(&path);
        cleanup(&path);
    }

    #[test]
    fn giving_the_reserve_back_never_cuts_another_runs_lines() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut first, path) = scratch_recorder("reserve-shared");
        let mut second = Recorder::create(&path).unwrap();
        for id in 1..=3 {
            let grant_id = GrantId::from_u64_for_test(id);
            first.record(Event::GrantExpired { grant_id });
            second.record(Event::GrantExpired { grant_id });
        }
        first.finish();
        second.finish();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 8, "three entries and a footer each");
        cleanup(&path);
    }

    #[test]
    fn a_transient_write_failure_leaves_an_interior_gap_and_a_footer() {
        let _fd = crate::capture::tests::fd_lock();
        // The file-only evidence of degradation, which is the whole point
        // of the policy: dropped entries must be able to form an INTERIOR
        // hole -- bracketed by real entries and named by an explicit
        // marker -- not merely a tail that ends the file indistinguishably
        // from a SIGKILL.
        let path = scratch_log_path("transient-failure");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        // A writable recorder first, so the gap has something before it.
        let mut rec = Recorder::create(&path).unwrap();
        rec.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(1),
        });
        // Now break the descriptor while leaving the path openable: the
        // transient-failure shape (a full filesystem the operator clears).
        rec.file = Some(File::open(&path).expect("a read-only handle rejects writes"));
        rec.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(2),
        });
        assert!(rec.is_degraded(), "the write failed and latched");
        assert_eq!(rec.dropped_entries(), 1);
        // The next entry finds the recorder degraded, recovers, and lands.
        rec.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(3),
        });
        assert!(!rec.is_degraded(), "recovery lifted the latch");
        rec.finish();

        let entries = read_log_allowing_gaps(&path);
        let kinds: Vec<&str> = entries.iter().map(|e| e.str("kind")).collect();
        assert_eq!(
            kinds,
            vec![
                "grant_expired",
                "recording_resumed",
                "grant_expired",
                "run_ended"
            ],
            "the marker sits INSIDE the log, between real entries"
        );
        // The gap is interior: entries exist on both sides of it, and the
        // skipped `seq` is exactly the dropped entry.
        let seqs: Vec<u64> = entries.iter().map(|e| e.u64("seq")).collect();
        assert_eq!(seqs, vec![1, 3, 4, 5], "seq 2 was consumed and lost");
        // And the gap describes itself rather than needing to be inferred.
        assert_eq!(entries[1].u64("dropped_entries"), 1);
        assert_eq!(entries[1].u64("attempt"), 1);
        // The footer -- unwritable before recovery existed -- states the
        // run total.
        assert_eq!(entries[3].str("kind"), "run_ended");
        assert_eq!(entries[3].u64("dropped_entries"), 1);
        cleanup(&path);
    }

    #[test]
    fn a_partial_line_is_terminated_so_the_next_line_stays_parseable() {
        let _fd = crate::capture::tests::fd_lock();
        // A write that lands a prefix and then fails leaves an
        // unterminated fragment. Left alone it would swallow whatever is
        // appended next -- gluing a later line onto it and producing
        // something that is neither a tolerable trailing fragment nor a
        // valid entry. Every line after the fragment must still parse.
        let path = scratch_log_path("partial-line");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Stand in for the prefix a failed `write_all` left behind.
        std::fs::write(&path, b"{\"schema_version\":1,\"run_id\":\"tru").unwrap();
        let mut rec = Recorder::with_file(
            File::open(&path).expect("a read-only handle rejects writes"),
            path.clone(),
        );
        // This write fails (and so does its `\n` terminator), so the
        // fragment is still unterminated and the recorder knows it.
        rec.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(1),
        });
        assert!(rec.is_degraded());
        // Recovery reopens the writable path; its first line must not be
        // glued onto the fragment.
        rec.record(Event::GrantExpired {
            grant_id: GrantId::from_u64_for_test(2),
        });
        assert!(!rec.is_degraded());
        rec.finish();

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0], "{\"schema_version\":1,\"run_id\":\"tru",
            "the fragment stays exactly one (invalid) line"
        );
        assert!(
            Json::parse(lines[0]).is_err(),
            "and it is the one invalid line a reader must tolerate"
        );
        for (i, line) in lines.iter().enumerate().skip(1) {
            if line.is_empty() {
                continue;
            }
            Json::parse(line).unwrap_or_else(|e| {
                panic!("line {} after the fragment must parse ({e}): {line}", i + 1)
            });
        }
        // The reader helper (which skips empties) sees a clean log after
        // the fragment is discarded.
        let after_fragment: String = text
            .lines()
            .skip(1)
            .map(|l| format!("{l}\n"))
            .collect::<Vec<_>>()
            .concat();
        std::fs::write(&path, after_fragment).unwrap();
        let entries = read_log_allowing_gaps(&path);
        let kinds: Vec<&str> = entries.iter().map(|e| e.str("kind")).collect();
        assert_eq!(
            kinds,
            vec!["recording_resumed", "grant_expired", "run_ended"]
        );
        cleanup(&path);
    }

    #[test]
    fn the_log_file_is_owner_only() {
        let _fd = crate::capture::tests::fd_lock();

        let (rec, path) = scratch_recorder("permissions");
        drop(rec);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the log carries identities; keep it private");
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        cleanup(&path);
    }

    #[test]
    fn a_pre_existing_world_readable_log_is_tightened_before_anything_is_written() {
        let _fd = crate::capture::tests::fd_lock();
        // `OpenOptions::mode` applies only when the file is CREATED, so
        // appending identities, peer uids and grant rows to an operator's
        // existing 0644 file would leave them world-readable -- the 0600
        // justification defeated by the one case it exists for.
        let path = scratch_log_path("pre-existing-mode");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644,
            "the fixture really is world-readable"
        );

        let mut rec = Recorder::create(&path).expect("an existing log is appendable");
        rec.record(Event::HandshakeBound {
            connection: ConnectionId::from_u64_for_test(1),
            peer: peer(),
            identity: &identity("vitrin://local/agent/demo"),
            credential_type: "static-token",
            credential_bytes: 32,
        });
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600,
            "the log must be private before an identity reaches it"
        );
        cleanup(&path);
    }

    #[test]
    fn a_symlinked_log_has_its_target_tightened_not_its_link() {
        let _fd = crate::capture::tests::fd_lock();
        // The finding's exact shape: `--recorder` aimed at a symlink into a
        // world-readable directory. `create(true)` follows the link, so the
        // privacy check must land on the descriptor -- and therefore on the
        // *target* -- or identities get appended to a 0644 file elsewhere.
        let dir = scratch_log_path("symlinked")
            .parent()
            .expect("scratch paths have a parent")
            .to_path_buf();
        let elsewhere = dir.join("world-readable");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, Permissions::from_mode(0o755)).unwrap();
        let target = elsewhere.join("shared.jsonl");
        std::fs::write(&target, b"").unwrap();
        std::fs::set_permissions(&target, Permissions::from_mode(0o644)).unwrap();
        let link = dir.join("log.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let mut rec = Recorder::create(&link).expect("a symlinked log is appendable");
        rec.record(Event::HandshakeBound {
            connection: ConnectionId::from_u64_for_test(1),
            peer: peer(),
            identity: &identity("vitrin://local/agent/demo"),
            credential_type: "static-token",
            credential_bytes: 32,
        });
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600,
            "the symlink's TARGET is what holds the identities, so it is what \
             must be private"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_log_target_that_is_not_a_regular_file_is_refused() {
        let _fd = crate::capture::tests::fd_lock();
        // A character device opens for append perfectly happily, so
        // without an explicit check the core would report "flight recorder
        // open" and write the session into nothing. A fifo would be worse:
        // a blocking write on the compositor thread. Neither is a log.
        let err = Recorder::create(Path::new("/dev/null"))
            .expect_err("a character device is not a log file");
        assert!(err.to_string().contains("regular file"), "{err}");
    }

    // -- actuation detail and its secrecy judgement ------------------------

    #[test]
    fn pointer_actuations_record_every_parameter_that_reconstructs_them() {
        let _fd = crate::capture::tests::fd_lock();
        // The verb alone cannot tell a move from a button press from a
        // scroll, so an entry carrying only `verb` fails the "a human can
        // reconstruct what was done" criterion for actuations even while
        // meeting it for captures. Coordinates, button codes and scroll
        // deltas leak nothing, so they are recorded in full.
        let (mut rec, path) = scratch_recorder("pointer-detail");
        let admitted = UseOutcome::Admitted {
            grant: GrantId::from_u64_for_test(1),
            tree: None,
            frame: None,
            spent_once: false,
            attention_claimed: false,
        };
        for (i, detail) in [
            ActuationDetail::Motion { x: -7, y: 1024 },
            ActuationDetail::Button {
                button: 0x110,
                pressed: true,
            },
            ActuationDetail::Button {
                button: 0x110,
                pressed: false,
            },
            ActuationDetail::Scroll {
                axis: Axis::Horizontal,
                value120: -240,
            },
        ]
        .into_iter()
        .enumerate()
        {
            rec.record(Event::UseDecision {
                connection: ConnectionId::from_u64_for_test(1),
                facet_wire_id: 20,
                // Distinct grants: an admitted use is never aggregated
                // anyway, but this keeps the test about detail alone.
                grant_wire_id: 10 + i as u32,
                verb: Verb::ACTUATE_POINTER,
                grant_row: Some(GrantId::from_u64_for_test(1)),
                detail: Some(detail),
                connect: None,
                outcome: &admitted,
            });
        }

        let entries = read_log(&path);
        assert_eq!(entries.len(), 4);
        // Every one is distinguishable from the others -- the property the
        // verb alone cannot provide.
        let actions: Vec<&str> = entries.iter().map(|e| e.str("input.action")).collect();
        assert_eq!(actions, vec!["move", "button", "button", "scroll"]);
        assert_eq!(entries[0].at("input.x"), &Json::Num(-7.0));
        assert_eq!(entries[0].u64("input.y"), 1024);
        assert_eq!(entries[1].u64("input.button"), 0x110);
        assert!(entries[1].bool("input.pressed"), "press and release differ");
        assert!(!entries[2].bool("input.pressed"));
        assert_eq!(entries[3].str("input.axis"), "horizontal");
        assert_eq!(entries[3].at("input.value120"), &Json::Num(-240.0));
        cleanup(&path);
    }

    #[test]
    fn typed_text_is_recorded_by_shape_and_digest_but_never_verbatim() {
        let _fd = crate::capture::tests::fd_lock();
        // The secrecy judgement, asserted rather than documented: agent
        // text is arbitrary user data -- passwords, tokens, private
        // correspondence -- so the flight recorder records how much was
        // typed and which string it was, never the string. There is no
        // opt-in flag in v0 that changes this.
        let secret = "hunter2-\u{1f512}-correct-horse-battery-staple";
        let (mut rec, path) = scratch_recorder("text-secrecy");
        let admitted = UseOutcome::Admitted {
            grant: GrantId::from_u64_for_test(1),
            tree: None,
            frame: None,
            spent_once: false,
            attention_claimed: false,
        };
        let detail = ActuationDetail::of(&UseKind::Text(SeatInputKind::Text {
            text: secret.to_string(),
        }));
        rec.record(Event::UseDecision {
            connection: ConnectionId::from_u64_for_test(1),
            facet_wire_id: 20,
            grant_wire_id: 10,
            verb: Verb::ACTUATE_TEXT,
            grant_row: Some(GrantId::from_u64_for_test(1)),
            detail,
            connect: None,
            outcome: &admitted,
        });

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains(secret),
            "typed text must NEVER appear in the log"
        );
        assert!(
            !raw.contains("hunter2"),
            "not even a prefix of it -- no truncated echo either"
        );
        let entries = read_log(&path);
        let e = &entries[0];
        assert_eq!(e.str("input.action"), "type");
        // Shape: enough to reconstruct that something substantial was
        // typed, and to pair two identical actuations.
        assert_eq!(e.u64("input.chars"), secret.chars().count() as u64);
        assert_eq!(e.u64("input.bytes"), secret.len() as u64);
        assert_eq!(e.str("input.digest_alg"), DIGEST_ALG);
        assert_eq!(
            e.str("input.digest"),
            ObservationDigest::of(secret.as_bytes()).to_hex(),
            "the digest identifies the string without holding it"
        );
        // The entry has no member a string could hide in.
        let Json::Obj(input) = e.at("input") else {
            panic!("input is an object");
        };
        let keys: Vec<&str> = input.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec!["action", "chars", "bytes", "digest_alg", "digest"],
            "no `text` member exists, in any configuration"
        );
        cleanup(&path);
    }

    #[test]
    fn a_capture_carries_a_frame_and_no_input_block() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("capture-no-input");
        let admitted = UseOutcome::Admitted {
            grant: GrantId::from_u64_for_test(1),
            tree: None,
            frame: Some(ObservedFrame {
                width: 4,
                height: 2,
                stride: 16,
                bytes: 32,
                digest: ObservationDigest::of(b"pixels"),
            }),
            spent_once: false,
            attention_claimed: false,
        };
        assert_eq!(
            ActuationDetail::of(&UseKind::Capture),
            None,
            "a capture actuates nothing"
        );
        rec.record(Event::UseDecision {
            connection: ConnectionId::from_u64_for_test(1),
            facet_wire_id: 20,
            grant_wire_id: 10,
            verb: Verb::OBSERVE,
            grant_row: Some(GrantId::from_u64_for_test(1)),
            detail: None,
            connect: None,
            outcome: &admitted,
        });
        let entries = read_log(&path);
        assert!(entries[0].is_null("input"), "a capture observes, not acts");
        assert!(!entries[0].is_null("frame"));
        cleanup(&path);
    }

    // -- bounding refusal floods (without ever touching B1) ----------------

    /// One refusal on `(conn-1, grant 10)`, as an ungranted facet's flood
    /// produces it: no row, `not_granted`, muted on the wire.
    fn record_not_granted(rec: &mut Recorder, verb: Verb) {
        let refused = UseOutcome::Refused {
            code: Refusal::NotGranted,
            voiced: false,
            reach: None,
        };
        rec.record(Event::UseDecision {
            connection: ConnectionId::from_u64_for_test(1),
            facet_wire_id: 20,
            grant_wire_id: 10,
            verb,
            grant_row: None,
            detail: None,
            connect: None,
            outcome: &refused,
        });
    }

    #[test]
    fn a_refusal_flood_costs_a_bounded_number_of_lines_but_is_never_silent() {
        let _fd = crate::capture::tests::fd_lock();
        // The chokepoint refuses `not_granted` at its FIRST step, before
        // the token bucket, so a facet whose grant never resolved granted
        // is judged with no rate ceiling at all. The wire coalesces; the
        // log must not be the remaining unbounded, unratelimited
        // disk-growth and compositor-stall vector.
        let (mut rec, path) = scratch_recorder("refusal-flood");
        const FLOOD: usize = 5_000;
        for _ in 0..FLOOD {
            record_not_granted(&mut rec, Verb::ACTUATE_POINTER);
        }
        // Nothing outstanding at shutdown.
        rec.finish();

        let entries = read_log(&path);
        let uses = of_kind(&entries, "use_decision");
        assert_eq!(
            uses.len(),
            1,
            "the first refusal of a run is written in full; repeats are not"
        );
        assert_eq!(uses[0].str("refusal"), "not_granted");
        assert!(uses[0].is_null("grant_id"), "an ungranted facet has no row");

        // ... but the condition is never silent: the repeats are counted.
        let summaries = of_kind(&entries, "use_refusal_summary");
        assert!(!summaries.is_empty(), "the flood must still be visible");
        assert!(
            entries.len() < FLOOD / 10,
            "a {FLOOD}-request flood must not buy {FLOOD} synchronous writes \
             (got {} lines)",
            entries.len()
        );
        let counted: u64 = summaries.iter().map(|s| s.u64("repeats")).sum();
        assert_eq!(
            counted + 1,
            FLOOD as u64,
            "every refusal is accounted for -- one in full, the rest counted"
        );
        let last = summaries.last().unwrap();
        assert_eq!(last.u64("total_in_run"), FLOOD as u64);
        assert_eq!(last.str("refusal"), "not_granted");
        assert_eq!(last.str("verb"), "actuate_pointer");
        assert_eq!(last.str("decision"), "refused");
        cleanup(&path);
    }

    #[test]
    fn different_refusals_are_separate_runs_and_neither_ends_the_other() {
        let _fd = crate::capture::tests::fd_lock();
        // Aggregation must never merge distinct conditions: a different
        // verb is a different fact and earns its own full line. It must not
        // end the other's run either, or alternating the two would buy a
        // line per request (GHSA-3fgp-rjxf-j6v6).
        let (mut rec, path) = scratch_recorder("refusal-run-boundary");
        const EACH: u64 = 2_000;
        for _ in 0..EACH {
            record_not_granted(&mut rec, Verb::ACTUATE_POINTER);
            record_not_granted(&mut rec, Verb::ACTUATE_TEXT);
        }
        rec.finish();

        let entries = read_log(&path);
        assert!(
            entries.len() < EACH as usize / 10,
            "{} alternating refusals wrote {} lines",
            2 * EACH,
            entries.len()
        );
        for verb in ["actuate_pointer", "actuate_text"] {
            let full = of_kind(&entries, "use_decision")
                .iter()
                .filter(|e| e.str("verb") == verb)
                .count();
            let repeats: u64 = of_kind(&entries, "use_refusal_summary")
                .iter()
                .filter(|e| e.str("verb") == verb)
                .map(|e| e.u64("repeats"))
                .sum();
            assert_eq!(full, 1, "{verb} is written in full once");
            assert_eq!(repeats, EACH - 1, "and the rest of {verb} is counted");
        }
        cleanup(&path);
    }

    /// One stale click on `node`, as [`crate::enforcement`] reports it.
    fn record_stale(rec: &mut Recorder, node: u32) {
        let stale = UseOutcome::Stale {
            grant: GrantId::from_u64_for_test(1),
            node,
            expected_epoch: 3,
            current_epoch: 7,
            retry_after_epoch: 0,
            cause: crate::semantic::Moved::gone(),
            counts: crate::semantic::InvalidationCounts::default(),
        };
        rec.record(Event::UseDecision {
            connection: ConnectionId::from_u64_for_test(1),
            facet_wire_id: 20,
            grant_wire_id: 10,
            verb: Verb::ACTUATE_POINTER,
            grant_row: Some(GrantId::from_u64_for_test(1)),
            detail: Some(ActuationDetail::ClickNode {
                node,
                expected_epoch: 3,
            }),
            connect: None,
            outcome: &stale,
        });
    }

    #[test]
    fn repeats_of_one_stale_answer_fold_and_the_fold_says_which() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("stale-flood");
        const FLOOD: u64 = 5_000;
        for _ in 0..FLOOD {
            record_stale(&mut rec, 42);
        }
        // A different node is a different answer, and says so.
        record_stale(&mut rec, 43);
        rec.finish();

        let entries = read_log(&path);
        let full = of_kind(&entries, "use_decision");
        assert_eq!(full.len(), 2, "one line per distinct stale answer");
        let summaries = of_kind(&entries, "use_refusal_summary");
        let repeats: u64 = summaries.iter().map(|e| e.u64("repeats")).sum();
        assert_eq!(repeats, FLOOD - 1, "every repeat is counted");
        assert!(entries.len() < FLOOD as usize / 10);
        for entry in [full[0], summaries[0]] {
            assert_eq!(entry.str("decision"), "stale");
            assert!(entry.is_null("refusal"));
            assert_eq!(entry.u64("current_epoch"), 7);
            assert_eq!(entry.u64("epoch.expected"), 3);
            assert_eq!(entry.u64("epoch.target"), 42);
        }
        cleanup(&path);
    }

    #[test]
    fn answers_that_never_repeat_are_bounded_per_connection_and_still_counted() {
        let _fd = crate::capture::tests::fd_lock();
        // The agent picks the node id, so it can make every answer a new
        // run. Folding alone would then write every one of them.
        let (mut rec, path) = scratch_recorder("distinct-flood");
        const FLOOD: u32 = 5_000;
        for node in 0..FLOOD {
            record_stale(&mut rec, node);
        }
        // Another connection's first refusal is not the flood's to swallow.
        rec.record(Event::UseDecision {
            connection: ConnectionId::from_u64_for_test(2),
            facet_wire_id: 20,
            grant_wire_id: 10,
            verb: Verb::OBSERVE,
            grant_row: None,
            detail: None,
            connect: None,
            outcome: &UseOutcome::Refused {
                code: Refusal::NotGranted,
                voiced: true,
                reach: None,
            },
        });
        rec.finish();

        let entries = read_log(&path);
        let full = of_kind(&entries, "use_decision");
        let overflow = of_kind(&entries, "use_refusal_overflow");
        assert!(
            entries.len() < FLOOD as usize / 10,
            "{FLOOD} distinct answers wrote {} lines",
            entries.len()
        );
        assert_eq!(full.last().unwrap().str("refusal"), "not_granted");
        let of_the_flood = full.len() as u64 - 1;
        let uncounted: u64 = overflow.iter().map(|e| e.u64("repeats")).sum();
        assert_eq!(of_the_flood + uncounted, u64::from(FLOOD));
        assert_eq!(overflow.last().unwrap().u64("total"), uncounted);
        cleanup(&path);
    }

    /// The egress proxy asks for every realm on one connection.
    #[test]
    fn one_realms_refused_connections_do_not_hide_anothers() {
        let _fd = crate::capture::tests::fd_lock();
        let (mut rec, path) = scratch_recorder("realm-flood");
        let mut refuse = |realm: &str, host: String| {
            let ask = EgressAsk {
                endpoint: crate::grants::NetEndpoint { host, port: 443 },
                asker: EgressAsker::Realm(RealmId::new(realm)),
                looked_up: None,
            };
            rec.record(Event::UseDecision {
                connection: ConnectionId::from_u64_for_test(1),
                facet_wire_id: 0,
                grant_wire_id: 0,
                verb: Verb::EGRESS,
                grant_row: None,
                detail: None,
                connect: Some(&ask),
                outcome: &UseOutcome::Refused {
                    code: Refusal::NotGranted,
                    voiced: true,
                    reach: None,
                },
            });
        };
        for n in 0..500 {
            refuse("realm-0", format!("h{n}.example"));
        }
        refuse("realm-1", "one.example".into());
        rec.finish();

        let entries = read_log(&path);
        let full = of_kind(&entries, "use_decision");
        assert_eq!(full.len(), MAX_RUNS_PER_CONNECTION + 1);
        let last = full.last().unwrap();
        assert_eq!(last.str("connect.realm"), "realm-1");
        assert_eq!(last.str("connect.host"), "one.example");
        let overflow = of_kind(&entries, "use_refusal_overflow");
        assert!(overflow.iter().all(|e| e.str("realm") == "realm-0"));
        let uncounted: u64 = overflow.iter().map(|e| e.u64("repeats")).sum();
        assert_eq!(uncounted, 500 - MAX_RUNS_PER_CONNECTION as u64);
        cleanup(&path);
    }

    #[test]
    fn admitted_captures_are_never_suppressed_by_refusal_bounding() {
        let _fd = crate::capture::tests::fd_lock();
        // B1 is absolute and outranks the flood bound: every ALLOWED
        // capture keeps its own entry with its own frame digest -- never
        // sampled, never aggregated, no exceptions -- even when it is
        // buried in a refusal flood on the same grant.
        let (mut rec, path) = scratch_recorder("b1-vs-bounding");
        let mut digests = Vec::new();
        for i in 0..40u8 {
            for _ in 0..25 {
                record_not_granted(&mut rec, Verb::ACTUATE_POINTER);
            }
            let digest = ObservationDigest::of(&[i; 64]);
            digests.push(digest.to_hex());
            let admitted = UseOutcome::Admitted {
                grant: GrantId::from_u64_for_test(1),
                tree: None,
                frame: Some(ObservedFrame {
                    width: 8,
                    height: 2,
                    stride: 32,
                    bytes: 64,
                    digest,
                }),
                spent_once: false,
                attention_claimed: false,
            };
            rec.record(Event::UseDecision {
                connection: ConnectionId::from_u64_for_test(1),
                facet_wire_id: 20,
                // The SAME grant the flood is on: the admission must not
                // be swallowed by its run.
                grant_wire_id: 10,
                verb: Verb::OBSERVE,
                grant_row: Some(GrantId::from_u64_for_test(1)),
                detail: None,
                connect: None,
                outcome: &admitted,
            });
        }
        rec.finish();

        let entries = read_log(&path);
        let allowed: Vec<&Json> = of_kind(&entries, "use_decision")
            .into_iter()
            .filter(|e| e.str("decision") == "allowed")
            .collect();
        assert_eq!(allowed.len(), 40, "every admitted capture kept its entry");
        let logged: Vec<&str> = allowed.iter().map(|e| e.str("frame.digest")).collect();
        assert_eq!(logged, digests, "each with its OWN digest, in order");
        // The refusals around them were bounded, so this is not merely
        // "nothing was aggregated at all".
        assert!(
            !of_kind(&entries, "use_refusal_summary").is_empty(),
            "the surrounding refusals really were aggregated"
        );
        cleanup(&path);
    }
}
