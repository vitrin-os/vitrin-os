// SPDX-License-Identifier: MPL-2.0
//! The enforcement chokepoint (P1.4.4, issue #28): the **single function**
//! through which every capture, every actuation and every launch passes --
//! [`Chokepoint::enforce_use`] -- checking `connection -> principal ->
//! grant -> verbs -> constraints` in exactly that order (PRD Doc 2 §5) and
//! voicing every refusal as `vitrin_grant.refused` from one emission site.
//!
//! `vitrin_launcher.launch` (since version 2) passes through the same
//! funnel, and since WS-E.1.1 (issue #207) it can actually *succeed*:
//! `realm_launch` is in
//! [`SERVED_VERB_BITS`](crate::grants::SERVED_VERB_BITS), so a grant row
//! may carry the bit and an admitted launch forks a realm through
//! [`UseEnv::launch`]. **This is the point at which a request on a socket
//! can make the trusted core create a process**, and routing it here is
//! what buys that a consent prompt, an expiry, revocation, the token
//! bucket, a realm cap and a journal entry naming who asked -- rather than
//! a second path beside the chain, which is what the one-path property
//! below exists to forbid. The mint that produces the facet
//! ([`vitrin_grant.get_launcher`](crate::principal)) stays structural and
//! always legal; the *use* is what is judged.
//!
//! Since issue #322 the same funnel carries the last two use classes the
//! IDL defines -- `vitrin_powerbox`'s `request_file`/`request_dir`
//! ([`UseKind::Designate`]) and `vitrin_egress.request_connect`
//! ([`UseKind::Egress`]) -- and at first neither could *succeed*:
//! `designate_file` and `egress` were both outside
//! [`SERVED_VERB_BITS`](crate::grants::SERVED_VERB_BITS), so no row carried
//! either bit and step 4 refused `not_granted`. That was the point of routing
//! them here rather than leaving them undispatched. An undispatched request
//! of the negotiated version is answered fatal `invalid_opcode` and the
//! connection dies -- a *grammar* answer to an *authority* question, which
//! is the fatal-vs-recoverable razor inverted. Routed here, "this deployment
//! serves no picker / no proxy" is an answer the client survives and can act
//! on, which is what every staged verb in this protocol is defined ahead of
//! its mechanism in order to buy. `designate_file` has since left that
//! posture: P2.6.6 (issue #190) put the bit in `SERVED_VERB_BITS` and the
//! core-drawn picker behind the `Designate` arm, so an admitted ask is handed
//! to `UseEnv::designate`, and a deployment with no picker root it can open
//! answers `internal` there rather than serving a verb with nothing behind
//! it. `egress` followed at P2.7.3 (issue #197): an admitted connection is
//! made by a proxy outside this process ([`crate::egress`]), and a deployment
//! without one answers `internal`. The same funnel judges the connections the
//! apps in a realm ask that proxy for ([`EgressAsker::Realm`]).
//!
//! **A connection to a name is judged twice** (P2.7.4, issue #198), because
//! where a name leads is not known until somebody asks, and asking is itself
//! something to have authority for: a lookup sends the name out of the machine.
//! The first time everything but the addresses is judged, and a use that passes
//! is sent to be looked up ([`Onward::LookUp`], [`UseOutcome::Resolving`]): it
//! has taken its token, so the grant's rate bounds the lookups too, and nothing
//! is voiced, journaled or spent of a `once`. The second time the whole chain
//! runs again with what was found, and step 5a' compares that with the
//! addresses in the grant's row. A host written as an address leads to itself,
//! so it is judged once, by the same comparison.
//!
//! # The one-path property (grep-provable)
//!
//! "Exactly one code path to the check" is this module's acceptance
//! criterion, and it is pinned mechanically, not by convention:
//!
//! - every facet request arm in [`crate::principal`] converges on
//!   [`Chokepoint::enforce_use`] (grep `enforce_use`);
//! - the grant table's chokepoint query `check_use_grant` is called from
//!   exactly one non-test site in the crate -- here;
//! - `vitrin_grant.refused` is constructed at exactly one site in the
//!   crate -- [`Chokepoint::voice_refusal`], one refusal voice for every
//!   use class this core serves (IDL `vitrin_grant`; that function's own
//!   docs name the one class it does not, and why);
//! - the capture mechanics entry [`crate::capture::render_frame`] and the
//!   emulated-input constructor `SeatInput::emulated` each have exactly
//!   one caller outside their home modules -- here, *after* admission.
//!   Since WS-E.2.4 (issue #216) `capture.rs` also holds
//!   [`crate::capture::render_screenshot`], the human screenshot key's
//!   encoder, and the clause above stays literally true because that is a
//!   **sibling** of `render_frame` rather than a caller of it. The scan says
//!   so in both directions: `render_screenshot` has zero occurrences in this
//!   file and exactly one outside its home module (`crate::screenshot`), and
//!   `crate::screenshot` contains none of the chokepoint's own identifiers.
//!   A human holds no grant and is no principal, so there was never a check
//!   for that path to pass; what keeps it from being a bypass is that it
//!   cannot produce a `frame_ready`, cannot reach a connection, and cannot be
//!   called at all without a `HumanGesture` only a physical chord mints;
//! - and [`GrantTable::holds_verb`] -- the attention event's **delivery
//!   filter**, added by WS-E.1.7 -- is named by the scan **as an exclusion**:
//!   zero occurrences in this file, exactly one outside the grant table. It
//!   is a query about who to *tell*, never about who may *act*, and pinning
//!   it by name is what keeps that distinction from being re-established by
//!   accident every time someone reads the list;
//!
//! - and the **compare-and-swap** (P2.3.3, C3): a node's epoch
//!   (`TreeSlot::node_epoch`) is read at exactly one non-test site outside
//!   its home module, inside [`compare_and_swap`], which is defined and
//!   called once, here; and `vitrin_grant.stale` is built at exactly one
//!   site, [`Chokepoint::voice_stale`]. One epoch-comparison site in the
//!   crate, so a second place that decided staleness is a red build rather
//!   than a review finding. A node in transition's settle estimate
//!   (`TreeSlot::settle_epoch`, P2.3.4) is read at that site too, and only
//!   there;
//!
//! - and the **address pin** (P2.7.4): [`GrantTable::connection_reach`], the
//!   comparison of where a connection leads with the addresses in the grant's
//!   row, is called from exactly one non-test site in the crate, step 5a' here.
//!   The proxy is told addresses and compares nothing;
//!
//! all of these are asserted by this module's `single_enforcement_path` test,
//! which scans the crate's sources -- the reviewer's grep, run by CI.
//! The scan matches whole identifiers, not call shapes, so an import
//! (plain, renamed, or glob), a UFCS call, or a fn-pointer take of a
//! guarded item trips it exactly like a direct call; and a bare
//! `#[cfg(test)]` item mid-file does not end a file's scan -- only the
//! trailing `mod tests` module does.
//!
//! # The decision chain (and where each refusal code sits)
//!
//! 1. **connection** -- structural, upstream of this function: the facet
//!    id resolved in *this* connection's object table (sender-constrained
//!    handles; a foreign id died fatal `invalid_object` in dispatch) and
//!    the connection is in its bound steady state.
//! 2. **principal** -- the verifier-canonical identity bound at `hello`,
//!    passed in [`UseRequest::principal`]; the grant-row cross-check below
//!    re-verifies ownership (defense in depth).
//! 3. **grant** -- the facet's co-minted grant handle must have resolved
//!    `granted` (a pending handle, or one that resolved denied/timed_out/
//!    unavailable/unsupported/busy, is `not_granted` -- the IDL's "use
//!    while pending, through an ungranted facet, or after any non-granted
//!    resolution"), and its row must be alive: `revoked` > `expired` (time
//!    or spent) per the table's documented precedence.
//! 4. **verbs** -- the facet's verb must be in the row's effective set
//!    (`not_granted` otherwise, unconditionally -- judged inside the same
//!    table query, before the row's death code, per the table's docs).
//! 5. **constraints & use-context** -- only a use that holds live
//!    authority reaches these, so a transient hold can never mask the
//!    honest authority answer (`consent_held` on an ungranted facet would
//!    tell the agent to wait for a prompt that changes nothing):
//!    a. `no_surface` (capture and actuation alike, but **never a
//!       launch**): the realm has no live view. A capture must serve
//!       "never a stale frame", and an actuation into a dead realm must
//!       be refused audibly, never swallowed -- the IDL's refusal entry
//!       is verb-neutral, prose pages 07/08 list `no_surface` in both
//!       actuators' applicable sets, and the sync-barrier discovery idiom
//!       (IDL `sync`) relies on every enforcement failure being voiced as
//!       an event. Judged first among the use-context gates and before
//!       the bucket, so a vacant realm never drains quota and a transient
//!       hold never masks the realm's death. A launch is exempt because a
//!       vacant realm is the state `realm_launch` exists to leave (IDL
//!       `refusal`: "a launch is never refused no_surface").
//!    a'. **node scope** (P2.2.6, issue #161; "Node-scoped grants" below):
//!       a row whose resource is `node:` reaches that node's subtree in the
//!       view's tree now. A pointer move outside its rectangles, a button or
//!       scroll unless the grant's last admitted move is still inside them,
//!       and a text unless the tree's one focused node is in the subtree are
//!       refused `not_granted`. After 5a, so a vacant realm still answers
//!       `no_surface`; before 5b-5d, because whether the grant reaches the
//!       target is the grant's own judgement, and an out-of-scope use spends
//!       no token (it counts against the refused-use ceiling, below). A
//!       capture and a tree read are never refused for scope.
//!    a''. **the compare-and-swap** (P2.3.2, C3; "Compare-and-swap" below):
//!       a node-addressed actuation (`click_node`, `reveal_node`,
//!       `type_into`) is performed only if its target is as the agent observed it at
//!       `expected_epoch`. Otherwise it is answered `vitrin_grant.stale`, a
//!       different event from `refused`, and nothing is delivered. After
//!       the grant and its scope, so a stale act from a revoked grant is
//!       refused `revoked` and learns nothing of the node; before 5b-5d,
//!       so a stale act is not held for a prompt or a hand and spends no
//!       token.
//!    b. `consent_held` (attention-contending -- actuation *and* layout, see
//!       [`UseKind::contends_for_attention`]): the principal's own prompt is
//!       up. Two prompts count: its pending petition
//!       ([`PetitionRegistry::prompt_up_for`] -- the mapping is
//!       documented in [`crate::petitions`]) and a designation of its own
//!       still waiting on the human ([`UseEnv::own_designation_pending`]).
//!       Layout joined at WS-E.1.4
//!       because a principal that could fullscreen over its own pending
//!       card would be arranging the decision it is waiting on.
//!    c. `preempted` (attention-contending, same set): physical human input
//!       owns **the realm this use acts on**
//!       ([`PhysicalPresenceMap::owns_target`], fed per realm at the
//!       input router's hook point). Moving the output out from under a
//!       hand already on the keyboard is the hazard a synthetic click
//!       poses, one step larger. Which realm that is differs by kind and
//!       the choice is made in one place, at the gate: a seat-delivered
//!       use is judged against the realm its **grant** names, a layout
//!       request against the realm **physical input currently follows**
//!       (it moves what the human is looking at rather than being
//!       delivered into anything). Per realm since WS-E.1.6 (issue #212):
//!       one session-wide answer refused an agent working in realm B
//!       because a human was typing in realm A, which is the
//!       concurrent-operation claim denied for no reason a human could
//!       see.
//!
//!       **`preempted` is conditional here since WS-E.1.7 (issue #232), and
//!       only for the two layout verbs.** Nested inside 5c, strictly after
//!       5b, is the human's own attention window ([`crate::attention`]): a
//!       core-owned Super tap opens a one-second, single-use window in which
//!       a `layout_focus`/`layout_arrange` use by a principal the `attention`
//!       event reached is **not** refused `preempted`. It exists because a
//!       human at an in-realm shell otherwise cannot ask it to switch realms
//!       — the Enter that sends the request is the physical input that
//!       forbids it. Seat-delivered uses are untouched: a hand still mutes an
//!       agent actuating into the realm the hand is in, and no human gesture
//!       can lift that. **The press delegates nothing** — it withdraws a
//!       transient courtesy the core extends to the human's typing, and every
//!       authority exercised afterwards came from a grant approved on a
//!       consent card.
//!    d. `rate_limited`: the per-grant token bucket -- deliberately the
//!       **last** gate, so a token is consumed if and only if the use is
//!       otherwise admitted: quota meters what would actually happen, and
//!       an agent blocked by a prompt, a human hand, or a dead realm is
//!       told that, not `rate_limited` noise (and never billed for it).
//!    `preempted` and `consent_held` never refuse a capture (IDL
//!    `vitrin_view`: observation is concurrent by design). `no_surface`
//!    is about the *surface*, not the seat: a live realm whose shim has
//!    not yet minted its seat still admits actuations, and dropping
//!    those events is the delivery edge's business (IDL
//!    `vitrin_shim_session.get_seat` -- a delivery matter, never an
//!    authority question).
//! 6. **admission** -- [`GrantTable::commit_use`] spends single-use
//!    authority (two-phase admission, the grant table's documented
//!    decision: a *refused* use never burns a `once`; a use that fails
//!    server-side *after* this point -- `internal` -- stays spent,
//!    fail-closed), then the operation runs: a capture renders and sends
//!    `frame_ready`, an actuation is wrapped `SeatInput::emulated` (B2:
//!    the origin tag says who really caused it) and handed to the
//!    embedder's delivery sink **naming the grant's own realm** (WS-E.1.6:
//!    the sink addresses per realm, so an actuation reaches the app its
//!    grant is over whether or not a human is looking at it). **The
//!    attention window is claimed here too** (WS-E.1.7), and only when 5c's
//!    exemption really did suppress a refusal: a refused use never burns
//!    it, exactly as a refused use never burns a `once` rung, and a use that
//!    needed no exemption leaves it open for the one that does.
//!
//! # What a refused use costs (GHSA-27vv-7chx-fj7h)
//!
//! A use that is not performed spends no token, and that is deliberate: quota
//! meters what would actually happen. It is still judged, so two things bound
//! what a client can take from the core with uses it knows will be refused:
//!
//! - **each is cheap**: a scope and the tree's focus are read from an index
//!   built once per latched tree ([`crate::semantic::TreeIndex`]), never by
//!   walking the tree at the use;
//! - **there are only so many**: [`Chokepoint::within_refused_use_ceiling`]
//!   counts every refused and every `stale` use of the connection, and past
//!   the ceiling the connection is closed `resource_exhausted`.
//!
//! # Compare-and-swap (P2.3.2)
//!
//! [`compare_and_swap`] is the one place in the core where an
//! `expected_epoch` is compared with anything, called from exactly one site,
//! step 5a''. It reads the view's [`semantic::TreeSlot`]: the node's epoch
//! (P2.3.1's per-node reading of the view's one counter, never a second
//! clock), the view's epoch, and the tree. The act is performed iff the
//! tree holds the node, its epoch is at most `expected_epoch`, and it offers
//! the act what it needs: a point in the view for a click, the one focus for
//! text, nothing more for a `reveal_node` (P2.3.9), whose usual target is a
//! node with no point in the view. Everything else is `stale`, carrying the view's epoch now; an
//! `expected_epoch` above that is fatal `invalid_argument`
//! ([`UseViolation::EpochAhead`]). `stale` is voiced at one site,
//! [`Chokepoint::voice_stale`], and is never coalesced.
//!
//! # Node-scoped grants (P2.2.6, issue #161)
//!
//! A `node:` row ([`crate::grants::ResourceRef::Node`]) is judged against
//! [`crate::semantic::NodeScope`], computed once at step 5a' from the same
//! [`UseEnv`] the operation then runs against, so a use is judged and
//! performed against one tree. While other text names the node than when the
//! grant was asked for, the scope is empty, as for a node that is gone
//! ([`crate::semantic::TreeSlot::still_names`]):
//!
//! - **capture**: [`capture::render_frame`] is given the scope's
//!   rectangles and redacts every other pixel before the digest and the
//!   copy, so the frame keeps its size and coordinates and what is outside
//!   never reaches the memfd. The pixels the tree does not yet describe
//!   ([`RealmViewFrame::undescribed`]) are redacted too: what was drawn since
//!   the shim last said its tree describes the surface, or the whole frame
//!   when that is not known.
//! - **observe_tree**: [`semantic::render_tree`] answers over the subtree
//!   ([`crate::semantic::TreeSlot::answer_scoped`]), whole or as a delta.
//! - **pointer**: a move is admitted at the point it is delivered to (after
//!   the clamp, one formula, [`clamp_point`]); a button or scroll is
//!   delivered at the grant's last admitted move, re-asserted first through
//!   the same single mint, because the principal's pointer is moved by its
//!   other grants on the realm too.
//! - **text**: admitted while the tree's one focused node is in the subtree,
//!   and only if no key in it can move focus before the rest of it arrives
//!   ([`text_stays_put`]): focus is judged once, for the whole string.
//!
//! Every one of these reads the tree **at the use**. A node the tree no
//! longer holds gives the empty scope, and node ids are never reissued
//! within a view (P2.2.1), so such a grant reaches nothing again: the
//! fail-closed reading of plan C8, where a guessed re-identification would
//! be authority redirection.
//!
//! # The gate this chain no longer has (WS-E.1.6, issue #212)
//!
//! Between 5c and the rate gate there used to be a **cross-realm delivery
//! guard**: the session had one input router and one delivery target, so a
//! grant naming any other realm was refused `internal` rather than having
//! its keystroke delivered into a different app. It was a stopgap, said so,
//! and is now **deleted** -- not relaxed. The realm travels with the
//! admitted event ([`UseEnv::grant_realm`] -> `session::route_seat`), so
//! there is no comparison left to make and nothing an agent can do to reach
//! a realm its grant does not name. The cross-principal denial-of-service
//! surface a `layout_focus` holder had over *other* principals' actuations
//! goes with it.
//!
//! # Decisions this task settles
//!
//! **Token-bucket state lives here, per connection, keyed by the wire
//! grant id -- not in the grant-table row.** Three reasons. (1) One
//! enforcement site: the table answers what rows *state*; a table-side
//! bucket would be a second place authority is enforced (the table's own
//! docs forbid it). (2) Lifetime: version-1 grants die with their
//! connection, and the [`Chokepoint`] is owned by the per-connection
//! server, so bucket state evaporates exactly when the authority does --
//! a core-global map would need a parallel cleanup contract and leak by
//! default. (3) The wire grant id is the key the *refusal-coalescing*
//! state needs anyway (a never-granted facet has no row id but its
//! refusals still coalesce "per grant"), and one wire grant maps to at
//! most one row forever (`resolved` fires exactly once), so the finer key
//! costs nothing. Bucket shape: capacity = `max_event_rate` (one second
//! of burst -- 100 captures against a 5/s grant admit exactly 5), refill
//! interval = `ceil(1s / rate)` so the sustained admitted rate can never
//! exceed the ceiling (fail-closed rounding), `retry_after_ms` =
//! time-to-next-whole-token, rounded up, never zero.
//!
//! **Rate-refusal granularity: per-capture refusals are uncoalesced
//! (IDL-mandated: one terminal per `capture_frame`, in request order);
//! fire-and-forget actuation refusals are coalesced at exactly the
//! delivery classification's two MAY-bounds** -- at most one
//! `refused(rate_limited)` per grant per bucket-refill window, and at
//! most one `refused` per grant per `(verb, code)` pair until a
//! subsequent request on that grant succeeds. Why coalesce at all: a
//! runaway 100/s actuator against a 5/s grant would otherwise be answered
//! with a ~95/s refusal storm -- wire noise the rate ceiling exists to
//! prevent, in the opposite direction. Why it is safe: the sync-barrier
//! idiom (conventions §6.4) needs only *at least one* refusal queued
//! before `done`, and each window/pair keeps its first as the
//! representative; the settled "excess events are dropped with an error
//! event, never silently" holds as the *condition* always being voiced --
//! per event where the IDL demands (captures), per window/pair where it
//! permits. The suppression state rides the same per-grant entry as the
//! bucket and is cleared by the next admitted use on that grant, exactly
//! as the classification specifies.
//!
//! **`consent_held` mapping**: decided and documented in
//! [`crate::petitions`] (prompt *shown* holds, `queued` does not; keyed by
//! verified identity across its connections; the hold ends when the
//! petition leaves the pending table). For petitions this module only
//! consults [`PetitionRegistry::prompt_up_for`], so P1.7.2's renderer
//! inherits the enforcement semantics by calling `mark_prompt_shown` -- no
//! chokepoint change. The second prompt, a file picker, holds from the ask's
//! admission to its terminal (IDL `vitrin_powerbox`), drawn yet or not: the
//! designation ledger answers it, through [`UseEnv::own_designation_pending`].
//!
//! # One natural emission site (the P1.4.5 seam, now consumed)
//!
//! Every decision -- allow or refuse, voiced or coalesced -- funnels
//! through the tail of [`Chokepoint::enforce_use`] and is summarized in
//! its returned [`UseOutcome`]; every refusal frame is built in
//! [`Chokepoint::voice_refusal`], whose result (`voiced`) rides back in
//! that same summary. The flight recorder (P1.4.5, [`crate::recorder`])
//! consumes exactly that return value at `enforce_use`'s single caller and
//! **does not appear in this module at all**: authority code stays
//! authority code, no third code path appears, and the grep-provable
//! single-path property is unaffected by the existence of a log.
//!
//! Two facts the recorder needs are therefore carried out through
//! [`UseOutcome`] rather than fetched by a second observer: the delivered
//! frame's B1 observation digest (produced on the capture copy path, see
//! [`crate::capture::render_frame`]) and whether this admission spent a
//! `once` rung ([`GrantTable::commit_use`]'s return).
//!
//! # Clock discipline
//!
//! Like the grant table and the petition registry, this module never
//! reads a clock: `enforce_use` takes the dispatch turn's injected `now`
//! and uses that single instant for the table judgement, the prompt and
//! preemption holds, the bucket, and the coalescing windows.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use vitrin_ipc::TransportError;
use vitrin_protocol::generated::vitrin_actuator_pointer::ButtonState;
use vitrin_protocol::generated::vitrin_egress::Failure;
use vitrin_protocol::generated::vitrin_grant::{self as grant, Refusal, Verb};
use vitrin_protocol::generated::vitrin_launcher as launcher;
use vitrin_protocol::generated::vitrin_view::{self as view, RowsFailure};

use crate::capture::{self, RealmViewFrame};
use crate::designation::{AskedFor, DesignationId};
use crate::egress::ConnectId;
use crate::grants::{
    ConnectionStanding, GrantId, GrantTable, Lookup, NetEndpoint, NodeTarget, OutOfReach, RealmId,
};
use crate::identity::PrincipalIdentity;
use crate::input::{PhysicalPresenceMap, SeatInput, SeatInputKind};
use crate::petitions::PetitionRegistry;
use crate::realm::MintedRealmId;
use crate::recorder::{ObservedFrame, ObservedTree};
use crate::rows::{AskedRows, RowsEnd, RowsId, RowsRange};
use crate::semantic::{self, InvalidationCounts, Moved, NodeScope};

/// Nanoseconds per second, for exact integer bucket arithmetic.
const NANOS_PER_SEC: u64 = 1_000_000_000;

/// The refused-use ceiling: how many uses one connection may have refused or
/// answered `stale`, as a burst and per second after it, before the core
/// closes it (`resource_exhausted`, IDL `vitrin_grant.refused`).
///
/// Such a use spends no token of its grant's rate, on purpose, and still
/// costs the core a judgement, so without a bound of their own these uses
/// were free without end (GHSA-27vv-7chx-fj7h). Fixed rather than the grant's
/// `max_event_rate`: at a grant of one event per second that would throw out
/// an honest agent for the second move of a drag that left its node. This one
/// is above the 1000 Hz of the fastest pointer an agent could imitate, which
/// is the floor the IDL promises.
const REFUSED_USES_PER_SEC: NonZeroU32 = NonZeroU32::new(1024).unwrap();

/// How long an admitted designation's terminal may stay owed (issue #343).
///
/// The IDL defines `timed_out` as expiring "on the deployment's own
/// deadline", so a number has to be chosen somewhere and this is the choice.
/// **Ninety seconds**, and the reasoning is that it is bounded by what a
/// human doing the thing actually takes, not by what is convenient:
///
/// - The floor is the task. Reading a card, finding a file and confirming is
///   tens of seconds for anyone not already looking at the right directory.
///   A thirty-second deadline would time out real people mid-decision, and a
///   timeout is not a neutral event -- with the default
///   [`crate::designation::TimeoutPolicy::Spends`] it costs the agent its
///   rung.
/// - The ceiling is the grab. A raised card holds the human's input, so an
///   abandoned one is a session the human has to notice and dismiss. Minutes
///   would make forgetting expensive.
///
/// Not configurable, and that is deliberate rather than an omission: what a
/// deployment gets to choose is what a timeout *means*
/// ([`crate::designation::TimeoutPolicy`]), which is a policy question about
/// authority. How long a human takes to pick a file is not.
pub(crate) const PICKER_DEADLINE: Duration = Duration::from_secs(90);

/// One facet-borne use, as the connection server resolved it from its
/// object table before calling the chokepoint (steps 1-2 of the chain:
/// the facet id was found in *this* connection's table, and `principal`
/// is the connection's verifier-canonical bound identity).
pub(crate) struct UseRequest<'a> {
    /// The facet object the request arrived on (`frame_ready` addresses
    /// it on success).
    pub facet_id: u32,
    /// The co-minted grant handle's wire id (`refused` addresses it, and
    /// the per-grant bucket/coalescing state keys on it).
    pub grant_wire_id: u32,
    /// The grant-table row behind the handle, if it resolved `granted`
    /// (`None` = pending or any non-granted resolution: `not_granted`).
    pub grant_row: Option<GrantId>,
    /// The connection's bound identity -- never client-claimed text.
    pub principal: &'a PrincipalIdentity,
    /// What the use does; its variant names the verb being exercised.
    pub kind: UseKind,
}

/// The operation a facet use performs. The variant *is* the verb: a
/// capture exercises `observe`, pointer events `actuate_pointer`, text
/// `actuate_text`, a launch `realm_launch` -- one facet, one verb bit
/// (IDL `request_grant`).
pub(crate) enum UseKind {
    /// `vitrin_view.capture_frame` (reply-bearing).
    Capture,
    /// `vitrin_view.observe_tree` (reply-bearing, since version 2; P2.1.6):
    /// the view's semantic tree. The same verb as a capture and the same
    /// classification on every predicate below, because it is the same act
    /// -- observing the realm this grant names -- delivered in a second
    /// form. Carries `since_version`, which chooses between a delta and a
    /// full tree after admission (P2.2.4) and is read by no authority step:
    /// a delta is the same tree, smaller. The one `observe_options` bit
    /// changes nothing before E2.4, so it is not carried.
    ObserveTree { since_version: u32 },
    /// `vitrin_view.request_rows` (reply-bearing, since version 2; P2.5.7):
    /// rows of a list in that tree, which the app has not drawn and is asked
    /// for. Classified as [`Self::ObserveTree`] is: it is the same verb, and
    /// what the app hands over is what its tree would say if a person scrolled
    /// the list. The one difference is that it names a node, so a `node:` grant
    /// refuses one outside its subtree where it narrows a tree.
    RequestRows(RowsAsk),
    /// `vitrin_actuator_pointer.move`/`button`/`scroll` (fire-and-forget).
    Pointer(SeatInputKind),
    /// `vitrin_actuator_text.type` (fire-and-forget).
    Text(SeatInputKind),
    /// `vitrin_actuator_pointer.click_node` (fire-and-forget, since version
    /// 2; P2.3.2): a primary-button click on a node of the grant's realm
    /// view's tree, performed only if the node is as the agent observed it
    /// at `expected_epoch` ([`compare_and_swap`]). The same verb and the
    /// same classification as [`Self::Pointer`] on every predicate below:
    /// it is a pointer actuation, addressed to a node rather than a pixel.
    ClickNode(NodeAct),
    /// `vitrin_actuator_text.type_into` (fire-and-forget, since version 2;
    /// P2.3.2): `type`'s text, delivered only if the node is as observed and
    /// is the tree's one focused node. Classified as [`Self::Text`] is.
    TypeInto(NodeAct, String),
    /// `vitrin_actuator_pointer.reveal_node` (fire-and-forget, since version
    /// 2; P2.3.9): ask the app to scroll the node into view, if it is as the
    /// agent observed it. Classified as [`Self::ClickNode`] is: it is the
    /// pointer verb's, it changes what the human sees, and it is delivered
    /// through the seat. The one difference is what [`compare_and_swap`] asks
    /// of the node ([`NodeNeed::Nothing`]).
    RevealNode(NodeAct),
    /// `vitrin_launcher.launch` (reply-bearing, since version 2): fork a
    /// new realm instance from the template **the grant names**. Carries
    /// no payload, and that emptiness is the security property -- the
    /// request has no arguments on the wire and this variant is where
    /// that stays true in the core.
    Launch,
    /// `vitrin_layout_focus.focus` (fire-and-forget, since version 2):
    /// bind the output to this grant's realm and send the human's own
    /// physical input there. One act, never two -- see the IDL interface.
    LayoutFocus,
    /// `vitrin_layout_arrange.set_fullscreen` (fire-and-forget, since
    /// version 2): whether this grant's realm view tracks the output's
    /// size or keeps its own and is letterboxed.
    LayoutArrange(LayoutMode),
    /// `vitrin_powerbox.request_file` and `vitrin_powerbox.request_dir`
    /// (reply-bearing, since version 2): ask the human to designate one
    /// file or one directory subtree.
    ///
    /// **One variant for both requests**, exactly as [`Self::Pointer`] is
    /// one variant for `move`/`button`/`scroll`: the variant is the *verb*
    /// (IDL `interface/@verb` is one value per interface), and both asks
    /// exercise `designate_file`. Which of the two was asked is not carried
    /// because nothing here reads it: the only answer this core can give is
    /// a `vitrin_grant.refused(designate_file, …)`, whose payload is the
    /// verb and the code, and terminals pair in request order so the client
    /// already knows which ask it answered.
    ///
    /// **Its use is admitted since P2.6.6 (issue #190).** `designate_file`
    /// is inside [`SERVED_VERB_BITS`](crate::grants::SERVED_VERB_BITS), so a
    /// petition naming it may resolve `granted` and a row may carry the bit;
    /// an ask through a facet whose grant lacks the bit is still refused
    /// `not_granted` at step 4 before any use-context gate is reached, and an
    /// admitted ask goes to [`UseEnv::designate`], where a deployment with no
    /// picker root it can open answers `internal` rather than serving a verb
    /// with nothing behind it. Until P2.6.6 every ask took the first path.
    /// The mint that produces the facet
    /// ([`vitrin_grant.get_powerbox`](crate::principal)) is structural and
    /// always legal, and the *ask* is what is judged -- the launcher's shape
    /// exactly, one rung earlier in its life.
    ///
    /// Carries [`AskedFor`] since issue #343: which of the two requests it
    /// was, and `request_file`'s `mode`. Both are things the picker needs
    /// and neither is a claim about *what* may be designated -- that is the
    /// human's to say at the card.
    ///
    /// Settled by P2.6.6 in the IDL rather than here: a designation ask is
    /// never refused `preempted` or `consent_held` (see
    /// [`Self::contends_for_attention`]), so this variant stays out of that
    /// set normatively, where it once stayed out to preserve a silence.
    Designate(AskedFor),
    /// `vitrin_egress.request_connect` (reply-bearing, since version 2):
    /// open one outbound connection to an endpoint this grant's resource
    /// names: a `net:` selector's one, or one of a template's.
    ///
    /// Carries what was asked for, which step 5a' compares with what the
    /// grant names and is pinned to. The *grammar* of the endpoint stays where
    /// grammar lives: [`crate::principal`]'s dispatch checks the IDL's `port`
    /// domain (1-65535, fatal `invalid_argument`), and the proxy's own framing
    /// does for an app's.
    Egress(EgressAsk),
}

/// One `request_rows`: what it asks for, and the number its connection's
/// server gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowsAsk {
    pub id: RowsId,
    pub range: RowsRange,
}

/// One outbound connection, as asked for (P2.7.3, issue #197).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EgressAsk {
    pub endpoint: NetEndpoint,
    pub asker: EgressAsker,
    /// Its host was looked up, and the use is judged for the second time.
    /// `None` the first time, and always for a host written as an address.
    pub looked_up: Option<LookedUp>,
}

impl EgressAsk {
    /// What looking the host up came to, once that is known.
    pub fn found(&self) -> Option<&Lookup> {
        self.looked_up.as_ref()?.found.as_ref()
    }
}

/// The end of one [`Onward::LookUp`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LookedUp {
    /// The row the use was judged on before it, whose token it took. An app's
    /// connection may be judged on another now, which has a rate of its own.
    pub under: GrantId,
    /// `None` when no answer is coming, which is `internal` unless the grant
    /// has a reason of its own by now.
    pub found: Option<Lookup>,
}

/// What the chokepoint has done about a connection it did not refuse, by the
/// one process that can ([`UseEnv::connect`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Onward {
    /// Nothing but the addresses is left to judge: look the host up, and have
    /// the use judged again with what is found.
    LookUp,
    /// Admitted: connect to one of these addresses, in this order, and to
    /// nothing else.
    Connect(Vec<IpAddr>),
    /// Admitted, and the host leads nowhere: say so to whoever asked.
    Nowhere(Failure),
}

/// Who asked for a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EgressAsker {
    /// The grant's own holder, by `request_connect` on its connection.
    Principal,
    /// A program in this realm, by connecting to the realm's proxy address.
    /// Only a grant over the same realm covers it, and the use is the grant
    /// holder's: it draws on the same rate and the same `once`.
    Realm(crate::grants::RealmId),
}

/// The arrangement a `set_fullscreen` asks for, re-stated in core terms so
/// the chokepoint and the session do not both import the wire enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutMode {
    /// The realm's view size tracks the output's: `configure` is re-sent
    /// with the output size now and on every later output resize.
    Fullscreen,
    /// The core imposes no size: nothing is sent, the realm keeps the size
    /// it has, and `Scene::compose` letterboxes it.
    Windowed,
}

/// A layout act the chokepoint **admitted**, handed to the embedder's
/// layout sink exactly as an admitted actuation is handed to
/// [`UseEnv::actuations`].
///
/// The realm is resolved by the caller from the grant row (never from an
/// argument -- neither layout request carries one), so a layout act can
/// only ever name the realm the human saw on the consent prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LayoutAct {
    /// Bind the output to this realm, and move the human's physical input
    /// with it.
    Focus { realm: crate::grants::RealmId },
    /// Put this realm in the named arrangement.
    Arrange {
        realm: crate::grants::RealmId,
        mode: LayoutMode,
    },
}

/// The target of a node-addressed actuation (P2.3.2): a core-owned node id
/// (nonzero; the dispatcher refuses 0 as grammar) and the tree version at
/// which the agent observed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NodeAct {
    pub node: u32,
    pub expected_epoch: u32,
}

impl UseKind {
    /// The verb this use exercises (also the `verb` argument of any
    /// refusal, which identifies the facet to the client, and the `verb`
    /// field of the flight recorder's `use_decision` entry).
    pub fn verb(&self) -> Verb {
        match self {
            UseKind::Capture | UseKind::ObserveTree { .. } | UseKind::RequestRows(_) => {
                Verb::OBSERVE
            }
            UseKind::Pointer(_) | UseKind::ClickNode(_) | UseKind::RevealNode(_) => {
                Verb::ACTUATE_POINTER
            }
            UseKind::Text(_) | UseKind::TypeInto(..) => Verb::ACTUATE_TEXT,
            UseKind::Launch => Verb::REALM_LAUNCH,
            UseKind::LayoutFocus => Verb::LAYOUT_FOCUS,
            UseKind::LayoutArrange(_) => Verb::LAYOUT_ARRANGE,
            UseKind::Designate(_) => Verb::DESIGNATE_FILE,
            UseKind::Egress(_) => Verb::EGRESS,
        }
    }

    /// Whether refusals of this use MAY be coalesced (fire-and-forget
    /// actuations and layout requests) or are per-request terminals
    /// (reply-bearing captures, launches, designation asks and connect
    /// requests) -- the delivery classification, conventions §6.
    ///
    /// The reply-bearing list is the one that grows: `request_file`,
    /// `request_dir` and `request_connect` each state "EXACTLY ONE terminal
    /// per request, in request order, never coalesced" in their own IDL
    /// descriptions, for the reason a capture's does -- a terminal that
    /// coalesced away leaves the client waiting forever for a resource it
    /// asked for.
    fn coalescible(&self) -> bool {
        !matches!(
            self,
            UseKind::Capture
                | UseKind::ObserveTree { .. }
                | UseKind::RequestRows(_)
                | UseKind::Launch
                | UseKind::Designate(_)
                | UseKind::Egress(_)
        )
    }

    /// Whether a realm with **no live view** refuses this use `no_surface`
    /// (step 5a). Three of the six use classes are exempt, and each
    /// exemption is normative in the IDL's `refusal` enum rather than an
    /// implementation preference -- which is why they are gathered into one
    /// named predicate instead of a `matches!` at the gate that a fourth
    /// class could quietly miss:
    ///
    /// * a **launch** ("a launch is never refused no_surface"): a vacant
    ///   realm is the state `realm_launch` exists to leave;
    /// * a **designation**: the descriptor is delivered to the realm's
    ///   *shim*, which exists from the moment the realm does, whether or not
    ///   its app has ever committed a surface;
    /// * an **egress** connection ("That is a NORMATIVE exemption a server
    ///   must implement, not an observation - the obvious implementation
    ///   refuses every non-launch use with no live view, and egress joining
    ///   that arm would be a bug"): a connection is not made to a window.
    ///
    /// Capture, both actuations and both layout verbs are refused, each for
    /// the reason the module docs give at step 5a.
    fn refused_by_a_vacant_realm(&self) -> bool {
        !matches!(
            self,
            UseKind::Launch | UseKind::Designate(_) | UseKind::Egress(_)
        )
    }

    /// Whether this use **contends for the human's attention**: it moves, or
    /// competes for, the thing the human is looking at or touching. The two
    /// actuations do; so do both layout requests, which is why they meet
    /// `consent_held` and `preempted` on the same terms (IDL
    /// `vitrin_grant.refusal`). A capture does not (observation is
    /// concurrent by design) and neither does a launch (it creates a realm
    /// rather than competing for one).
    ///
    /// **Named for what it means, not for the noun it used to share.** It was
    /// called `attention-shaped` until WS-E.1.7 (issue #232), which put a wire
    /// event *named* `attention` a few lines below meaning something entirely
    /// different -- the human's own signal, which *lifts* a refusal this
    /// predicate selects for. A free rename then; a permanent reading hazard
    /// in the one function where misreading it is most expensive.
    ///
    /// **Egress is excluded normatively, and so is designation since
    /// P2.6.6.** The IDL settles egress -- "It is never refused preempted
    /// or consent_held either ... an outbound socket neither reaches the
    /// human's realm nor is visible to the human". For designation it once
    /// left both codes open ("a server must not read the silence as licence
    /// to give either code a third meaning"), and this predicate excluded
    /// `Designate` so as to decide nothing while `designate_file` was
    /// unserved and no answer was observable. P2.6.6 closed the set in the
    /// IDL: a designation ask is NEVER refused `preempted` (that code
    /// exists for something delivered into the human's realm past the
    /// human, and an ask whose purpose is to put a card in front of that
    /// human is refused by their presence only if presence is read
    /// backwards) and NEVER `consent_held` (a second card in front of one
    /// human is answered where the card is, by `vitrin_powerbox.refusal`
    /// `busy`, after admission). The verb is served, so the exclusion is
    /// observable now, and it is normative rather than vacuous. What
    /// `consent_held` names for designation is the reverse direction: while
    /// a designation of this principal's own is pending, its ACTUATION is
    /// refused `consent_held` and its observation continues.
    pub(crate) fn contends_for_attention(&self) -> bool {
        matches!(
            self,
            UseKind::Pointer(_)
                | UseKind::Text(_)
                | UseKind::ClickNode(_)
                | UseKind::RevealNode(_)
                | UseKind::TypeInto(..)
                | UseKind::LayoutFocus
                | UseKind::LayoutArrange(_)
        )
    }

    /// Whether the chokepoint needs [`UseEnv::grant_realm`] resolved for
    /// this use: the two actuations and the two layout requests, which name
    /// a realm to the embedder or are judged against one's physical
    /// presence, **and a launch**, whose template is the grant's realm.
    ///
    /// Named and public so `PrincipalServer::serve_facet_use` asks the kind
    /// rather than re-deriving the set with its own `matches!` — the
    /// duplicate that existed until WS-E.1.1 and would have silently
    /// handed the launch arm `None` (and therefore `internal`) the moment
    /// the verb became servable. A **capture** is still excluded, which is
    /// what keeps the high-rate path free of the realm-name clone.
    ///
    /// A **designation** is in the set since P2.6.6 (issue #190), for the
    /// reason a launch is: a designated descriptor is delivered *into* the
    /// realm's shim, so the obligation records which realm and the
    /// redemption re-asks whether it is still the same live realm -- the
    /// realm name is resolved at admission, from the grant row, exactly as
    /// a launch's template is. An **egress** connection is in it since P2.7.3
    /// (issue #197): one an app asked for is covered only by a grant over the
    /// realm that app is in, which step 5a' compares.
    pub(crate) fn names_a_realm(&self) -> bool {
        self.contends_for_attention()
            || matches!(
                self,
                UseKind::Launch | UseKind::Designate(_) | UseKind::Egress(_)
            )
    }

    /// The two **layout** uses, and only those — the exact set the human's
    /// attention key may lift `preempted` for
    /// ([`crate::attention::AttentionSignal::exempt`], WS-E.1.7).
    ///
    /// A strict subset of [`Self::contends_for_attention`], and the difference
    /// between the two is the whole security claim: an actuation delivered
    /// through the seat is **never** exempted, so a human's hand still mutes an
    /// agent acting in the realm the hand is in, and no gesture of theirs can
    /// lift that. Deliberately a named predicate beside its superset rather
    /// than a `match` arm at the chokepoint, so the two sets sit next to each
    /// other and a future verb has to choose between them on purpose.
    pub(crate) fn is_layout(&self) -> bool {
        matches!(self, UseKind::LayoutFocus | UseKind::LayoutArrange(_))
    }

    /// Whether this use is **delivered into a realm through that realm's
    /// seat**, which is what decides *whose* physical presence preempts it
    /// (step 5c).
    ///
    /// Only the two actuations are. A layout request is emphatically not:
    /// `focus` exists precisely to *move* which realm the human's input
    /// follows, and `set_fullscreen` addresses a shim's `configure`, which is
    /// not the seat at all. That difference is exactly why the two are judged
    /// against different realms' presence.
    ///
    /// This predicate used to gate the cross-realm delivery guard, which
    /// WS-E.1.6 deleted along with the one-target placeholder it defended;
    /// what survives is the narrower question above.
    fn delivered_through_the_seat(&self) -> bool {
        matches!(
            self,
            UseKind::Pointer(_)
                | UseKind::Text(_)
                | UseKind::ClickNode(_)
                | UseKind::RevealNode(_)
                | UseKind::TypeInto(..)
        )
    }

    /// The node a node-addressed actuation targets and what the act needs
    /// of it, `None` for every other use: what [`compare_and_swap`] judges.
    fn node_act(&self) -> Option<(NodeAct, NodeNeed)> {
        match self {
            UseKind::ClickNode(act) => Some((*act, NodeNeed::Point)),
            UseKind::TypeInto(act, _) => Some((*act, NodeNeed::Focus)),
            UseKind::RevealNode(act) => Some((*act, NodeNeed::Nothing)),
            _ => None,
        }
    }
}

/// The per-turn environment the embedder provides alongside a dispatched
/// message: everything the chokepoint's use-context judgements and the
/// admitted operation need, borrowed for the call.
pub(crate) struct UseEnv<'a> {
    /// Whether the asking principal has a designation of its own still
    /// waiting on the human: the second prompt behind `consent_held` (step
    /// 5b). Answered by [`crate::designation::Ledger::owes`], which keys on
    /// the principal, so an ask on one of its connections holds its uses on
    /// all of them.
    pub own_designation_pending: bool,
    /// The realm's latest completed view, `None` while the realm has no
    /// surface (shim never attached, crashed, or exited): the
    /// `no_surface` judgement (capture and actuation alike) and the
    /// capture/clamp source.
    pub realm_view: Option<&'a RealmViewFrame<'a>>,
    /// The same realm's semantic tree slot (P2.1.6; P2.2.4: its committed
    /// tree, the trees retained as delta bases, and its epoch), resolved on
    /// the same line as [`Self::realm_view`], from the same realm id, behind
    /// the same liveness filter -- `None` exactly when that realm has no live
    /// view, so a dead realm's tree is as unreachable as its pixels. Read by
    /// one arm only, an admitted `observe_tree`; the `no_surface` gate reads
    /// [`Self::realm_view`] for a tree as for a frame, so the two uses of
    /// the observe verb cannot disagree about whether a realm is vacant.
    pub realm_tree: Option<&'a crate::semantic::TreeSlot>,
    /// The versions the requesting `vitrin_view` object was served (P2.2.4):
    /// `Some` for an `observe_tree`, whose answer depends on them and adds
    /// to them, `None` for every other use. The object's own record, never
    /// another object's: a version served to one observer is not one the
    /// other holds (`observe_tree`'s trigger 2).
    pub tree_observer: Option<&'a mut crate::semantic::ServedVersions>,
    /// Physical-input presence **per realm**, fed at the input router's hook
    /// point: the `preempted` judgement. Which realm's entry that judgement
    /// reads is chosen at the gate, from [`Self::grant_realm`] or
    /// [`Self::physical_realm`] — see step 5c.
    pub presence: &'a PhysicalPresenceMap,
    /// **The human's own attention signal** (WS-E.1.7, issue #232): the short,
    /// single-use window a core-owned Super tap opens, read by exactly one
    /// judgement — the exemption nested inside step 5c, for the two layout
    /// verbs only.
    ///
    /// A `&RefCell` rather than a borrow of the contents, because this is the
    /// one environment fact the chokepoint **writes**: the window is claimed at
    /// step-6 admission, and only when the exemption actually suppressed a
    /// refusal. It is the same `Rc<RefCell<_>>` the router's hook opens
    /// ([`crate::session::Kernel::attention`]), reached through the router, so
    /// it cannot be a second signal nothing writes.
    ///
    /// **It delegates nothing.** The press is the human saying their hand is
    /// off this app, not authorising anything: every authority exercised after
    /// it came from a grant approved on a consent card. See
    /// [`crate::attention`].
    pub attention: &'a std::cell::RefCell<crate::attention::AttentionSignal>,
    /// **The realm the human's physical input currently follows**, or `None`
    /// when no realm is bound (`session::physical_seat_target`, which follows
    /// the output binding a `layout_focus` holder moves).
    ///
    /// Consulted by exactly one judgement — `preempted` for a **layout**
    /// request — because a layout act is not delivered into a realm at all: it
    /// moves what the human is looking at, so the human it can steal from is
    /// the one in the realm they are already in, not the one the grant names.
    ///
    /// This field replaces `seat_reaches_grant_realm`, which asked whether the
    /// session's single seat happened to serve the grant's realm and refused
    /// `internal` when it did not (the chokepoint's old step 5d). WS-E.1.6
    /// deleted that question: seat delivery is per realm now, so an actuation
    /// always reaches the realm its grant names and there is nothing to
    /// compare. A value rather than a callback because there is exactly one
    /// answer per dispatch turn.
    pub physical_realm: Option<&'a crate::grants::RealmId>,
    /// Where admitted actuations go, already origin-tagged `emulated` and
    /// **addressed to the realm the grant names** (at runtime: that realm's
    /// seat state in the session's input router, reached through
    /// `session::route_seat`; tests: a capture buffer). Delivery beyond this
    /// sink -- including dropping events for a seatless or dead realm -- is
    /// the delivery edge's business, never an authority question.
    ///
    /// The realm is a parameter rather than something the sink derives,
    /// because deriving it is exactly the bug WS-E.1.6 closed: a sink that
    /// picked the target itself would deliver an agent's keystroke into
    /// whichever realm the session happened to be showing.
    pub actuations: &'a mut dyn FnMut(&crate::grants::RealmId, SeatInput),
    /// **The realm this grant names**, resolved by the caller from the
    /// grant row -- the same resolution that produced
    /// [`Self::realm_view`], from the same row, on the same line.
    ///
    /// Needed by the layout arms, which must name a realm to the embedder and
    /// must never take one from the wire (neither layout request carries a
    /// realm argument, precisely so that a holder can only ever move the realm
    /// the human saw on its consent prompt), and — since WS-E.1.6 — by the
    /// actuation arms, which must name the realm the event is **delivered
    /// into**, and by step 5c, which must name the realm whose physical
    /// presence preempts a seat-delivered use.
    ///
    /// `None` when the row is gone, which is unreachable past step 3; every
    /// arm that needs it surfaces that impossible case as the IDL's
    /// `internal` rather than guessing a realm.
    pub grant_realm: Option<&'a crate::grants::RealmId>,
    /// Where admitted **layout** acts go (at runtime:
    /// `session::apply_layout`, which binds the output and re-sends
    /// `configure`; tests: a log).
    ///
    /// A second sink beside [`Self::actuations`] rather than a widened
    /// one, because the two are different kinds of thing: an actuation is
    /// an input event with an origin tag that the delivery edge may drop,
    /// and a layout act is a change to the session's presentation that
    /// nothing downstream may reinterpret.
    pub layout: &'a mut dyn FnMut(LayoutAct),
    /// **Where an admitted launch forks** (WS-E.1.1, issue #207): given the
    /// realm the *grant* names, mint an instance id and create the process,
    /// or say why not.
    ///
    /// Three shapes here are load-bearing and none is an economy:
    ///
    /// - **It takes a realm and nothing else.** No command, no argument, no
    ///   id. `launch` carries no arguments on the wire and this signature
    ///   is where that stays true inside the core: the template comes from
    ///   [`Self::grant_realm`], resolved from the grant row exactly as the
    ///   layout arms' realm is, so a holder can only ever launch the
    ///   template the human saw on its consent card.
    /// - **It returns a [`MintedRealmId`]**, a type only
    ///   `RealmRegistry::mint_instance` constructs. The chokepoint
    ///   therefore *cannot* answer `launched` with anything a client
    ///   supplied -- there is no value of that type reachable from a wire
    ///   decode.
    /// - **It is synchronous, and the fork is inside it.** `launched` is a
    ///   terminal, so a deferred fork would mean replying success and
    ///   discovering failure afterwards, with no way to voice the IDL's
    ///   `internal`. What the runtime *does* defer is only the attach
    ///   sequence after the child exists (`configure`, the loop
    ///   registration, the registry insert), none of which can turn a
    ///   forked realm back into a refusal.
    pub launch: &'a mut dyn FnMut(LaunchAsk<'_>) -> Result<MintedRealmId, LaunchRefusal>,
    /// **Where an admitted designation raises the picker** (issue #343);
    /// `None` in a deployment that has no picker.
    ///
    /// The inverse of [`Self::launch`] in exactly one of that field's three
    /// properties, and identical in the other two.
    ///
    /// - **It takes a realm and the ask, and nothing else off the wire.**
    ///   Same as `launch`: the realm comes from [`Self::grant_realm`].
    /// - **It returns a [`DesignationId`]**, a type only
    ///   `designation::Ledger::open` constructs -- so the chokepoint cannot
    ///   name an obligation a client supplied.
    /// - **It is asynchronous, and that is the whole point.** The picker goes
    ///   up and this returns; the human has not answered. `Ok` means the
    ///   obligation was recorded and its terminal will arrive through a
    ///   redemption. `Err` means no card was raised at all, and the terminal
    ///   is produced in this same call.
    ///
    /// **`None` answers `internal`, loudly**, on exactly the terms the
    /// unreachable arm did before it: a verb served with no mechanism behind
    /// it is the condition the IDL forbids. Presence of this sink -- not
    /// `SERVED_VERB_BITS` alone -- is what a deployment must add, so widening
    /// the verb bit without shipping a picker cannot silently start
    /// admitting.
    pub designate: &'a mut dyn FnMut(DesignateAsk<'_>) -> Result<DesignationId, DesignateRefusal>,
    /// **Where a connection goes that was not refused** (P2.7.3, issue #197):
    /// to the proxy, to be looked up or made for as long as this row lives.
    /// Asynchronous like [`Self::designate`], and `None` when there is no
    /// proxy to ask, which the chokepoint answers `internal`.
    ///
    /// The number returned names what is owed. An admitted connection an app
    /// asked for has none: the proxy is already holding that one, so telling it
    /// is the end of it, and the return is not read.
    pub connect: &'a mut dyn FnMut(GrantId, &NetEndpoint, Onward) -> Option<ConnectId>,
}

/// Why an admitted designation raised no picker.
///
/// [`LaunchRefusal`]'s sibling and deliberately not [`Refusal`] itself, for
/// that type's reason: letting a mechanism name an authority code would let
/// the embedder invent an authority answer no authority check produced.
/// Three variants, mapped at one site.
///
/// **Two variants, and only one of them is an authority answer.**
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesignateRefusal {
    /// **This deployment has no picker at all.** Not a policy answer: a verb
    /// served with no mechanism behind it is the condition the IDL forbids,
    /// so it maps to `internal` and says so in the log. A deployment whose
    /// configured picker root could not be opened at startup answers this.
    Unavailable,
    /// **The sink produced this ask's one terminal itself, on the facet.**
    ///
    /// The chokepoint must then voice nothing at all, and this variant is how
    /// the sink says so. It is *not* a refusal code and carries none: what
    /// went out is `vitrin_powerbox.refusal`, the picker's own terminal
    /// vocabulary, sent by the thing that owns cards.
    ///
    /// It exists because the ledger's two open refusals -- a card already up
    /// for this principal, and the ledger at its resource bound -- are **not**
    /// chokepoint refusals. Both were once mapped to `capacity`, and the IDL
    /// forbids that in as many words: `capacity` means the deployment is at
    /// its REALM capacity and is reachable only through `realm_launch`, so a
    /// server voicing it for a full picker ledger "would answer a question
    /// about cards with a code about realms, and an agent reading it
    /// correctly would conclude the deployment could launch no realm". Both
    /// are also discovered *after* the ask was admitted, which is exactly the
    /// boundary between the two voices.
    ///
    /// Without this variant the sink had no way to answer on the facet at
    /// all: the chokepoint's `Ok` arm demands a `DesignationId` the ledger
    /// refused to mint, and its `Err` arm voices a second terminal on top of
    /// the one the sink already sent. Exactly one terminal per admitted ask
    /// is the property; this is what keeps it.
    Answered,
}

/// Everything the embedder is told about an admitted designation ask.
///
/// [`LaunchAsk`]'s sibling, and the enumeration is the security claim in the
/// same way. Only one field came off the wire -- `ask`, whose two shapes the
/// generated decoder validated -- and it names *which of the two requests*,
/// never *what to designate*. What may be designated is the human's to say,
/// at the card, and nothing here narrows or widens it.
///
/// **Several fields are read by no shipped sink**, for the reason above: the
/// only sink installed today refuses without looking. They are carried anyway
/// because they are what a redemption will need, and because a struct that
/// grew them later would grow them at the call site rather than here, where
/// the "nothing off the wire but `ask`" claim is stated and checked.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct DesignateAsk<'a> {
    /// The realm the designated descriptor will be delivered into: the realm
    /// the *grant row* names, never a client's choice.
    pub realm: &'a RealmId,
    /// The verifier-canonical identity bound at `hello`.
    pub principal: &'a PrincipalIdentity,
    /// The row the chain judged.
    pub grant: GrantId,
    /// The `vitrin_powerbox` facet the ask arrived on, and the
    /// `vitrin_grant` handle a refusal is addressed to.
    pub facet_id: u32,
    pub grant_wire_id: u32,
    /// Which of the two asks, from the wire.
    pub ask: AskedFor,
    /// Whether this admission spent a `once` rung -- the fact a redemption
    /// needs to tell "this row reads `Spent` because I spent it" from "this
    /// row died". See [`crate::designation::DesignationTicket`].
    pub spent_once: bool,
    /// When the obligation dies unredeemed.
    pub deadline: Instant,
}

/// Everything the embedder is told about an admitted launch — and the
/// enumeration is the security claim, so read it as an exhaustive list.
///
/// Three fields. **None of them came off the wire**: the template is the
/// realm the *grant row* names, the principal is the verifier-canonical
/// identity bound at `hello`, and the grant is the row the chain judged.
/// `vitrin_launcher.launch` carries no arguments at all, so there is
/// nothing else it *could* carry — and adding a field here later would be
/// a visible change at a site whose whole point is that it has none.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LaunchAsk<'a> {
    /// The realm whose configuration names the program to fork: the realm
    /// the human saw on this grant's consent card, never a client's choice.
    pub template: &'a crate::grants::RealmId,
    /// Who asked, for the flight recorder's `realm_spawned` entry.
    pub principal: &'a PrincipalIdentity,
    /// Which authority they exercised, likewise.
    pub grant: GrantId,
}

/// Why an admitted launch could not create a realm -- the two refusal codes
/// reachable *after* the authority chain has said yes.
///
/// Deliberately not [`Refusal`] itself: the sink answers about creating a
/// realm, and letting it name any refusal code would let the embedder
/// invent an authority answer (`not_granted` from a spawn path) that no
/// authority check produced. Two variants, mapped at one site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchRefusal {
    /// The deployment is at [`crate::realm::MAX_REALMS`]. A **policy**
    /// answer, not a failure -- which is why the IDL gave it its own code
    /// rather than folding it into `internal`.
    Capacity,
    /// The fork, the exec, or the spawn-time program audit failed. The
    /// IDL's `internal`: "a spawn failure the core did not choose".
    Internal,
}

/// How one use was decided -- the chokepoint's summary of its own
/// decision, and the shape the flight recorder (P1.4.5) consumes. Every
/// fact the recorder's `use_decision` entry states is here, so the recorder
/// observes the chokepoint through its return value and never appears
/// inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UseOutcome {
    /// Admitted: the operation ran (frame sent, or actuation handed to
    /// the sink) under this grant row.
    Admitted {
        grant: GrantId,
        /// The delivered observation's identity (B1) -- `Some` for an
        /// admitted capture, `None` for an actuation, which delivers no
        /// frame to identify.
        frame: Option<ObservedFrame>,
        /// The delivered tree's identity (B1, P2.1.6) -- `Some` for an
        /// admitted `observe_tree`, `None` for every other use. A field of
        /// its own beside `frame` rather than a second meaning of it, so the
        /// recorder's `frame` member keeps describing pixels and nothing
        /// else.
        tree: Option<ObservedTree>,
        /// Whether this admission consumed a `once` rung's single use --
        /// the active-to-spent grant lifecycle transition, reported at the
        /// instant it happens.
        spent_once: bool,
        /// Whether this admission **spent the human's attention window**
        /// (WS-E.1.7): `true` exactly when step 5c would have refused
        /// `preempted` and the exemption suppressed it. Carried out through
        /// the return value for the same reason `spent_once` is -- the
        /// recorder observes the chokepoint through its outcome and never
        /// appears inside it, so a journal exists without a third code path.
        attention_claimed: bool,
    },
    /// **Admitted, and the one terminal is owed** (issue #343).
    ///
    /// The chain said yes and step 6 committed -- the `once` rung is spent,
    /// the rate token is taken, the coalescing marks are cleared -- and the
    /// operation's terminal cannot be produced inside this dispatch, because
    /// it waits on a human.
    ///
    /// **This is the variant the launch arm's docs said could not exist**,
    /// and the reason it can exist here is that same argument in reverse.
    /// `launched` is a terminal whose *failure* is discovered in the fork, so
    /// deferring it would mean replying success and finding out afterwards
    /// with no way to voice `internal`. A designation has no such failure to
    /// discover: the ask either was admitted or was not, and what happens
    /// next is the human's answer, which the IDL already models as a
    /// separate voice.
    ///
    /// The obligation itself lives in [`crate::designation::Ledger`], not
    /// here -- this variant carries its *name*, so the outcome stays `Copy`
    /// and the recorder still observes the chokepoint through a value.
    Owed {
        grant: GrantId,
        /// The obligation's name in the ledger.
        designation: DesignationId,
        /// How long it has, as a duration: this module reads no clock and
        /// the journal writes no absolute times.
        expires_in_ms: u32,
        spent_once: bool,
        attention_claimed: bool,
    },
    /// **Admitted, and the terminal waits on the far end** (P2.7.3, issue
    /// #197): the proxy was asked to connect, and its answer settles this
    /// obligation as `connected`, `connect_failed` or a refusal.
    /// [`Self::Owed`]'s shape for a wait on a machine instead of a human.
    Connecting {
        grant: GrantId,
        connect: ConnectId,
        spent_once: bool,
    },
    /// **Admitted, and the terminal waits on the app** (P2.5.7): the caller
    /// puts the request to the realm's shim, and what comes of it settles this
    /// obligation through [`Chokepoint::settle_rows`]. Nothing was observed
    /// yet.
    Asking {
        grant: GrantId,
        rows: RowsId,
        /// The grant's `node:` target, which the rows are judged against once
        /// more when they come.
        node: Option<NodeTarget>,
        spent_once: bool,
    },
    /// **Not judged yet** (P2.7.4): the host of a connection has to be looked
    /// up first, and then the use is judged again. It took a token of the
    /// grant's rate and nothing else, and nothing was said, so there is nothing
    /// to journal.
    Resolving { grant: GrantId, connect: ConnectId },
    /// Refused with this code; `voiced` says whether a `refused` event
    /// was actually emitted (`false` = coalesced away under the delivery
    /// classification's MAY-bounds -- possible only for actuations). `reach`
    /// says why a connection was outside its grant, for the flight recorder
    /// alone: on the wire that is `not_granted`, like all authority a grant
    /// does not have.
    Refused {
        code: Refusal,
        voiced: bool,
        reach: Option<OutOfReach>,
    },
    /// A node-addressed actuation the grant authorized but the core did
    /// not perform, answered `vitrin_grant.stale` (P2.3.2): the target is
    /// not as an act at `expected_epoch` requires. Nothing was delivered,
    /// no token was spent and no `once` rung burnt, so it admitted nothing.
    /// `retry_after_epoch` is nonzero iff the target is in transition
    /// (P2.3.4). `cause` says why and `counts` is the view's invalidation
    /// work so far (P2.3.7's attribution), both for the flight recorder
    /// alone: neither is on the wire.
    Stale {
        grant: GrantId,
        node: u32,
        expected_epoch: u32,
        current_epoch: u32,
        retry_after_epoch: u32,
        cause: Moved,
        counts: InvalidationCounts,
    },
    /// **Admitted, and then fatal** (P2.2.4): the chain said yes and step 6
    /// committed, and only the admitted operation could tell that the
    /// request named something a correct client never sends. No terminal is
    /// sent; the embedder closes the connection with the violation's wire
    /// error.
    ///
    /// Why after admission and not at decode, where every other fatal
    /// argument is caught: the check reads the view's state, and a holder
    /// the chain would refuse must learn nothing of that state, not even by
    /// whether its connection survives. The same order C3 states for
    /// staleness: authority first.
    Fatal {
        grant: GrantId,
        violation: UseViolation,
        spent_once: bool,
        attention_claimed: bool,
    },
}

/// The terminal of an admitted `request_rows` ([`Chokepoint::settle_rows`]),
/// and what the flight recorder says of it.
#[derive(Debug)]
pub(crate) struct SettledRows {
    pub frame: Vec<u8>,
    /// The rows, for a `rows_ready`.
    pub fd: Option<OwnedFd>,
    /// [`RowsEnd::label`].
    pub outcome: &'static str,
    /// How many rows are delivered, and their payload's identity (B1).
    pub delivered: Option<(u32, ObservedTree)>,
}

/// What made an admitted use fatal ([`UseOutcome::Fatal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UseViolation {
    /// `observe_tree` named a `since_version` above the view's epoch: a
    /// version the view never had (IDL, fatal `invalid_argument`).
    TreeVersionAhead { since_version: u32 },
    /// A node-addressed actuation named an `expected_epoch` above the view's
    /// epoch (IDL `click_node`, fatal `invalid_argument`). Decided by
    /// [`compare_and_swap`], after the grant is judged and before anything
    /// is spent, so its outcome carries `spent_once` and
    /// `attention_claimed` both false.
    EpochAhead { expected_epoch: u32 },
}

/// What an admission reports, whether its terminal was produced or is owed.
///
/// **One accessor so the two consumers cannot drift.** `serve_facet_use`
/// journals `grant_spent` and `attention_claimed` off the outcome, and a use
/// whose terminal is deferred spent exactly the same rung and exactly the
/// same attention window a synchronous one did -- at the same instant, in the
/// same step 6. Reading those facts through a `match` at each site is how one
/// of them would eventually forget the new arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Admission {
    pub grant: GrantId,
    pub spent_once: bool,
    pub attention_claimed: bool,
}

impl UseOutcome {
    /// The admission facts, for an outcome that admitted anything.
    ///
    /// Exhaustive by intent: a new outcome variant has to decide here whether
    /// it admitted, rather than falling through a wildcard into "it did not".
    pub(crate) fn admission(self) -> Option<Admission> {
        match self {
            UseOutcome::Admitted {
                grant,
                spent_once,
                attention_claimed,
                ..
            }
            | UseOutcome::Owed {
                grant,
                spent_once,
                attention_claimed,
                ..
            }
            | UseOutcome::Fatal {
                grant,
                spent_once,
                attention_claimed,
                ..
            } => Some(Admission {
                grant,
                spent_once,
                attention_claimed,
            }),
            // Neither contends for the human's attention, so neither spends a
            // press.
            UseOutcome::Connecting {
                grant, spent_once, ..
            }
            | UseOutcome::Asking {
                grant, spent_once, ..
            } => Some(Admission {
                grant,
                spent_once,
                attention_claimed: false,
            }),
            UseOutcome::Resolving { .. }
            | UseOutcome::Refused { .. }
            | UseOutcome::Stale { .. } => None,
        }
    }
}

/// A refusal decided by the chain, before emission. `retry_after_ms` is
/// nonzero only for [`Refusal::RateLimited`] by construction (the only
/// constructor that sets it is [`Refuse::rate_limited`]); the emission
/// site re-enforces the invariant defensively.
#[derive(Debug, Clone, Copy)]
struct Refuse {
    code: Refusal,
    retry_after_ms: u32,
    reach: Option<OutOfReach>,
}

impl Refuse {
    fn code(code: Refusal) -> Self {
        Self {
            code,
            retry_after_ms: 0,
            reach: None,
        }
    }

    fn rate_limited(retry_after_ms: u32) -> Self {
        Self {
            retry_after_ms,
            ..Self::code(Refusal::RateLimited)
        }
    }

    fn out_of_reach(why: OutOfReach) -> Self {
        Self {
            reach: Some(why),
            ..Self::code(Refusal::NotGranted)
        }
    }
}

/// Why the decision chain did not admit a use: a refusal on the grant's
/// authority or use-context (`vitrin_grant.refused`), or, for a
/// node-addressed actuation the grant authorized, the compare-and-swap's
/// answer (P2.3.2): the target is stale (`vitrin_grant.stale`), or the
/// request named an epoch the view never had (fatal).
enum Denial {
    Refuse(Refuse),
    Stale {
        grant: GrantId,
        act: NodeAct,
        current_epoch: u32,
        retry_after_epoch: u32,
        cause: Moved,
        counts: InvalidationCounts,
    },
    EpochAhead {
        grant: GrantId,
        expected_epoch: u32,
    },
    /// Nothing refuses this connection so far, and where it leads is not known
    /// ([`Onward::LookUp`]).
    Unresolved {
        grant: GrantId,
    },
}

/// What a node-addressed actuation needs of its target beyond being as
/// observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeNeed {
    /// `click_node`: a point of the node in the view to click.
    Point,
    /// `type_into`: the node is the tree's one focused node.
    Focus,
    /// `reveal_node`: nothing. A node with no point in the view is what the
    /// request is for.
    Nothing,
}

/// [`compare_and_swap`]'s verdict.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cas {
    /// The node is as observed and offers the act what it needs; for a
    /// click, the view point to click.
    Current { point: Option<(f64, f64)> },
    /// Not performed; `current_epoch` is the view's epoch now, and
    /// `retry_after_epoch` the epoch the target is expected to settle at
    /// when it is in transition, else 0 (P2.3.4); `cause` and `counts`
    /// are what [`UseOutcome::Stale`] records.
    Stale {
        current_epoch: u32,
        retry_after_epoch: u32,
        cause: Moved,
        counts: InvalidationCounts,
    },
    /// `expected_epoch` is above the view's epoch.
    Ahead,
}

/// The per-grant token bucket enforcing `constraints.max_event_rate`
/// over observation and actuation alike (PRD Doc 2 §5.2/§8). Integer
/// arithmetic on injected instants; capacity = rate (one second of
/// burst); refill interval rounded **up** so the sustained admitted rate
/// never exceeds the stated ceiling.
#[derive(Debug)]
struct TokenBucket {
    /// Whole tokens currently available.
    tokens: u32,
    /// The credit horizon: refill has been granted for time up to here;
    /// the sub-interval remainder beyond it stays banked.
    anchor: Instant,
}

/// Nanoseconds per token at `rate` events/second, rounded up (fail-closed:
/// a truncated interval would admit fractionally more than the ceiling).
/// Never zero: `div_ceil` of a positive numerator is at least 1.
fn interval_ns(rate: NonZeroU32) -> u64 {
    NANOS_PER_SEC.div_ceil(u64::from(rate.get()))
}

impl TokenBucket {
    /// A fresh bucket, born full at `now`: a grant's first uses may burst
    /// up to one second's worth before the sustained rate binds.
    fn full(rate: NonZeroU32, now: Instant) -> Self {
        Self {
            tokens: rate.get(),
            anchor: now,
        }
    }

    /// Refill-then-take at `now`. `Ok(())` consumed one token; `Err(ms)`
    /// is the rate-limit refusal with the IDL's refill hint: milliseconds
    /// until the next whole token accrues, rounded up, never zero.
    fn take(&mut self, rate: NonZeroU32, now: Instant) -> Result<(), u32> {
        let interval = u128::from(interval_ns(rate));
        let capacity = rate.get();
        let elapsed = now.saturating_duration_since(self.anchor).as_nanos();
        let credit = elapsed / interval;
        if credit > 0 {
            let total = u128::from(self.tokens) + credit;
            if total >= u128::from(capacity) {
                // Full bucket: excess credit is dropped, the horizon
                // restarts here (the petition bucket's precedent).
                self.tokens = capacity;
                self.anchor = now;
            } else {
                self.tokens = total as u32;
                // Advance by exactly the credited time. Bounded: credit <
                // capacity <= u32::MAX and credit * interval <= elapsed,
                // so the product fits u64 and the anchor never passes now.
                self.anchor += Duration::from_nanos((credit * interval) as u64);
            }
        }
        if self.tokens > 0 {
            self.tokens -= 1;
            Ok(())
        } else {
            // Empty implies credit == 0 above, so anchor <= now < anchor
            // + interval: the wait is positive and the ceiling keeps the
            // hint nonzero (IDL: nonzero exactly for rate_limited).
            let next_token_at = self.anchor + Duration::from_nanos(interval as u64);
            let wait = next_token_at.saturating_duration_since(now);
            let ms = wait
                .as_nanos()
                .div_ceil(1_000_000)
                .clamp(1, u128::from(u32::MAX)) as u32;
            Err(ms)
        }
    }
}

/// Per-grant enforcement state (keyed by wire grant id -- module docs):
/// the token bucket, lazily created from the row's effective ceiling on
/// the first admitted-path check, and the actuation-refusal coalescing
/// marks, cleared by the next admitted use.
#[derive(Debug, Default)]
struct GrantUseState {
    bucket: Option<TokenBucket>,
    /// What its `observe_tree`s have cost the event loop, and its
    /// `request_rows`s the thread that reads their answers, beside `bucket`,
    /// which counts them.
    walks: semantic::WalkBudget,
    /// `(verb bits, refusal wire code)` pairs already voiced since the
    /// last admitted use on this grant (coalescing rule: at most one per
    /// pair until a subsequent request succeeds).
    muted_pairs: BTreeSet<(u32, u32)>,
    /// Suppress further `rate_limited` refusals until this instant (at
    /// most one per bucket-refill window).
    rate_muted_until: Option<Instant>,
    /// A `node:` grant's last admitted pointer move, in view coordinates:
    /// where its button and scroll land (P2.2.6). `None` until it moves.
    node_point: Option<(f64, f64)>,
}

impl GrantUseState {
    /// An admitted use ends every coalescing window on this grant: the
    /// next refusal of any kind is voiced afresh.
    fn clear_mutes(&mut self) {
        self.muted_pairs.clear();
        self.rate_muted_until = None;
    }
}

/// The enforcement chokepoint of one principal connection: owns the
/// per-grant buckets and coalescing state, and exposes the **single**
/// enforcement function, [`Chokepoint::enforce_use`]. One instance per
/// connection (held by the connection's `PrincipalServer`), so its state
/// dies with the connection exactly as version-1 grants do.
#[derive(Debug, Default)]
pub(crate) struct Chokepoint {
    states: BTreeMap<u32, GrantUseState>,
    /// [`REFUSED_USES_PER_SEC`], over every grant of the connection.
    refused_uses: Option<TokenBucket>,
}

impl Chokepoint {
    pub fn new() -> Self {
        Self::default()
    }

    /// Count one judged use against the refused-use ceiling
    /// ([`REFUSED_USES_PER_SEC`]) if it was refused or `stale`. `false` when
    /// the connection is past it: the caller closes it.
    ///
    /// Asked by [`Self::enforce_use`]'s one caller, of the outcome it just
    /// recorded, so every refusal counts whichever step gave it and whether
    /// or not it was voiced.
    pub fn within_refused_use_ceiling(&mut self, outcome: &UseOutcome, now: Instant) -> bool {
        match outcome {
            UseOutcome::Refused { .. } | UseOutcome::Stale { .. } => self
                .refused_uses
                .get_or_insert_with(|| TokenBucket::full(REFUSED_USES_PER_SEC, now))
                .take(REFUSED_USES_PER_SEC, now)
                .is_ok(),
            _ => true,
        }
    }

    /// **THE enforcement chokepoint** (PRD Doc 2 §5; issue #28): every
    /// `capture_frame`, `move`, `button`, `scroll`, and `type` passes
    /// through this function and no other authority decision exists on
    /// those paths. Checks `connection -> principal -> grant -> verbs ->
    /// constraints` (the first two are the caller's structural
    /// preconditions -- module docs), emits at most one terminal per use
    /// (`frame_ready` or `refused` for a capture, in request order and
    /// never coalesced; possibly-coalesced `refused` for actuations), and
    /// performs the admitted operation. Protocol-level infallible: every
    /// failure after decode is a typed recoverable refusal, and only
    /// transport death surfaces as `Err`.
    pub fn enforce_use<F>(
        &mut self,
        req: UseRequest<'_>,
        grants: &mut GrantTable,
        petitions: &PetitionRegistry,
        env: UseEnv<'_>,
        now: Instant,
        send: &mut F,
    ) -> Result<UseOutcome, TransportError>
    where
        F: FnMut(&[u8], Option<BorrowedFd<'_>>) -> Result<(), TransportError>,
    {
        let verb = req.kind.verb();
        let coalescible = req.kind.coalescible();
        // The human's attention window, iff step 5c below actually used it to
        // suppress a `preempted` refusal. Declared out here because it is
        // *spent* at step 6 and nowhere else: a use refused by a later gate
        // (the bucket is the only one) drops it unclaimed, exactly as a refused
        // use never burns a `once` rung.
        let mut exemption: Option<crate::attention::Exemption> = None;
        // A `node:` grant's reach at this use (P2.2.6), computed once at
        // step 5a' and read again by the operation it admits, so the use is
        // judged and performed against the same tree.
        let mut scope: Option<NodeScope<'_>> = None;

        // The decision chain (module docs). Every early exit is a typed
        // refusal -- fail closed: no path falls through to the operation
        // without an explicit admission.
        // A node-addressed click's view point, found by the
        // compare-and-swap at step 5a'' and clicked by the operation it
        // admits, so the click lands where the node was judged to be.
        let mut click_point: Option<(f64, f64)> = None;
        // Where a connection may go, found by step 5a' and gone to by the
        // operation it admits.
        let mut reached: Option<Lookup> = None;

        let decision: Result<crate::grants::Allowed, Denial> = 'decide: {
            // Step 3, grant: a handle that never resolved `granted`
            // confers nothing (use while pending, or after any
            // non-granted resolution).
            let Some(row) = req.grant_row else {
                break 'decide Err(Denial::Refuse(match &req.kind {
                    // An app presents no grant of its own, so having none here
                    // means that none in its realm names where it is going.
                    UseKind::Egress(EgressAsk {
                        asker: EgressAsker::Realm(_),
                        ..
                    }) => Refuse::out_of_reach(OutOfReach::Name),
                    _ => Refuse::code(Refusal::NotGranted),
                }));
            };
            // Steps 3-4, grant liveness + verbs (+ the expiry constraint,
            // checked on use): the grant table's single judgement.
            let allowed = match grants.check_use_grant(row, req.principal, verb, now) {
                Ok(allowed) => allowed,
                Err(reason) => break 'decide Err(Denial::Refuse(Refuse::code(reason.into()))),
            };
            // Step 5, use-context on live authority.
            // 5a, no_surface -- capture, actuation and layout alike: never
            // a stale frame, and never input swallowed by a dead realm.
            // Three classes are exempt and the predicate names all three
            // with the IDL clause behind each; it used to be an inline
            // `!matches!(_, Launch)` here, which is exactly the shape that
            // would have swept a later exempt class into the refusing arm
            // without anyone reading the sentence that forbids it.
            if req.kind.refused_by_a_vacant_realm() && live_view(env.realm_view).is_none() {
                break 'decide Err(Denial::Refuse(Refuse::code(Refusal::NoSurface)));
            }
            // 5a', the endpoint (P2.7.3, P2.7.4): an `egress` grant reaches
            // each host and port it names, at the addresses that host was
            // pinned to, and for an app's connection only the realm that app
            // is in.
            // Anything else is authority the row does not hold.
            if let UseKind::Egress(ask) = &req.kind {
                let in_realm = match &ask.asker {
                    EgressAsker::Principal => true,
                    EgressAsker::Realm(realm) => env.grant_realm == Some(realm),
                };
                if !in_realm {
                    break 'decide Err(Denial::Refuse(Refuse::code(Refusal::NotGranted)));
                }
                reached =
                    match grants.connection_reach(allowed.grant_id, &ask.endpoint, ask.found()) {
                        Ok(reached) => reached,
                        Err(why) => break 'decide Err(Denial::Refuse(Refuse::out_of_reach(why))),
                    };
            }
            // 5a', node scope (P2.2.6, module docs "Node-scoped grants"): a
            // `node:` grant reaches its node's subtree in the view's tree
            // now. An actuation outside it is refused `not_granted`, the
            // answer the row gives for authority it does not hold, and
            // nothing is delivered. A capture and a tree read are never
            // refused for scope: they are narrowed to it below. After 5a,
            // so a vacant realm still answers `no_surface`; before 5b-5d,
            // because whether the grant reaches the target is the grant's
            // own judgement and use-context comes after it.
            if let Some(node) = allowed.node {
                let reach = node_scope(node, &env);
                let inside = match &req.kind {
                    UseKind::Capture | UseKind::ObserveTree { .. } => true,
                    UseKind::Pointer(SeatInputKind::Motion { x, y }) => {
                        let (x, y) = clamp_point(*x, *y, live_view(env.realm_view));
                        reach.covers_point(x, y)
                    }
                    UseKind::Pointer(
                        SeatInputKind::Button { .. } | SeatInputKind::Scroll { .. },
                    ) => self
                        .states
                        .get(&req.grant_wire_id)
                        .and_then(|state| state.node_point)
                        .is_some_and(|(x, y)| reach.covers_point(x, y)),
                    UseKind::Text(SeatInputKind::Text { text }) => {
                        reach.holds_focus() && text_stays_put(text)
                    }
                    // A node-addressed actuation (P2.3.2) is in scope iff
                    // its target is in the granted subtree now. A target
                    // the tree no longer holds is in no subtree, so it is
                    // refused here and never compared: an id the grant does
                    // not reach is not judged for staleness, and a holder
                    // cannot learn by probing which ids outside its subtree
                    // exist. Its cost is named in the IDL: under a `node:`
                    // grant a removed target is answered `not_granted`
                    // where a whole-realm grant hears `stale`.
                    UseKind::ClickNode(act) | UseKind::RevealNode(act) => reach.holds(act.node),
                    // The same answer for the same reason: an id outside the
                    // subtree is refused whether or not it exists.
                    UseKind::RequestRows(ask) => reach.holds(ask.range.node),
                    UseKind::TypeInto(act, text) => reach.holds(act.node) && text_stays_put(text),
                    // Admission serves `node:` only for the three verbs
                    // above, so nothing else reaches here; if it did, a
                    // selector that cannot narrow a use must not carry it.
                    _ => false,
                };
                if !inside {
                    break 'decide Err(Denial::Refuse(Refuse::code(Refusal::NotGranted)));
                }
                scope = Some(reach);
            }
            // 5a'', the compare-and-swap (P2.3.2, IDL `click_node`): a
            // node-addressed actuation is performed only if its target is as
            // the agent observed it. **Authority first, then staleness**:
            // after steps 3-4 and 5a', so a grant that is not granted,
            // expired or revoked, or does not reach the target, is refused
            // that and never answered `stale` -- a holder whose authority is
            // gone learns nothing of whether the node changed. After 5a,
            // because a vacant realm has no tree to compare against and
            // `no_surface` says more. Before 5b-5d: a stale act would still
            // be stale once a prompt closed or a hand lifted, so it is not
            // held back for either, and the bucket is the last gate so a
            // stale act spends no token.
            if let Some((act, need)) = req.kind.node_act() {
                match compare_and_swap(act, need, &env) {
                    Cas::Current { point } => click_point = point,
                    Cas::Stale {
                        current_epoch,
                        retry_after_epoch,
                        cause,
                        counts,
                    } => {
                        break 'decide Err(Denial::Stale {
                            grant: allowed.grant_id,
                            act,
                            current_epoch,
                            retry_after_epoch,
                            cause,
                            counts,
                        })
                    }
                    Cas::Ahead => {
                        break 'decide Err(Denial::EpochAhead {
                            grant: allowed.grant_id,
                            expected_epoch: act.expected_epoch,
                        })
                    }
                }
            }
            if req.kind.contends_for_attention() {
                // **Whose realm the human's hand has to be in** for this use
                // to be preempted (5c below), and the one place the two
                // answers are chosen between (WS-E.1.6, issue #212).
                //
                // - A use **delivered through the seat** (pointer, text) acts
                //   on the realm its grant names, so that is the realm whose
                //   presence decides. This is the narrowing decision 4 buys:
                //   a human typing in realm A no longer mutes an agent
                //   working in realm B.
                // - A **layout** request is not delivered into a realm at all;
                //   it moves what the human is looking at. `focus` in
                //   particular takes the output *away from* the realm the
                //   human's hand is in, which is precisely the theft 5c
                //   exists to stop, and the grant's realm is the realm being
                //   moved *to*. So layout is judged against the realm
                //   physical input currently follows — which is exactly the
                //   session-wide behaviour layout had before this change,
                //   because physical input only ever accumulates presence in
                //   the realm it is addressed to.
                let preempted_by = if req.kind.delivered_through_the_seat() {
                    env.grant_realm
                } else {
                    env.physical_realm
                };
                // 5b, consent_held (attention-contending uses only): the
                // principal's own prompt is up. A layout request meets
                // this on the same terms an actuation does, and for a
                // sharper reason: the prompt IS the human's attention, and
                // a principal that could fullscreen a realm over its own
                // pending prompt's card -- or move the output away from
                // it -- would be arranging the very decision it is waiting
                // on. (Invariant 3 makes the card itself untouchable
                // whatever this gate does; this gate is the layer above,
                // and both exist.) Its own file picker is such a prompt too:
                // the human's keyboard is in it, and nobody would see what
                // the agent did behind it.
                if petitions.prompt_up_for(req.principal) || env.own_designation_pending {
                    break 'decide Err(Denial::Refuse(Refuse::code(Refusal::ConsentHeld)));
                }
                // 5c, preempted (attention-contending uses only): physical
                // human input owns the target right now. A focus request
                // yields to a hand on the keyboard for the same reason a
                // synthetic click does -- moving the output out from under
                // a human mid-keystroke is the theft this verb is
                // separately attenuable in order to bound.
                if env.presence.owns_target(preempted_by, now) {
                    // ...**unless the human just said their hand is off it**
                    // (WS-E.1.7, issue #232). The exemption nests inside 5c
                    // and strictly after 5b, and it is narrow in three
                    // independent ways:
                    //
                    // - **Layout only.** A seat-delivered use is untouched: a
                    //   human's hand still mutes an agent actuating into the
                    //   realm the hand is in, and no human gesture can lift
                    //   that. What the attention key answers is the loop a
                    //   human is *in* -- the Enter that tells a shell to
                    //   switch realms is the physical input that forbids the
                    //   switch.
                    // - **This principal only**, and only if the `attention`
                    //   event actually reached it at press time
                    //   (`AttentionSignal::exempt`). A grant resolving inside
                    //   the window cannot race in.
                    // - **Once.** `Exemption` is not `Copy`, cannot be minted
                    //   outside `crate::attention`, and is consumed by `claim`
                    //   at step 6 -- so one press admits at most one layout
                    //   use and a second claim is a compile error.
                    //
                    // It **delegates nothing**: the press is the human making
                    // a statement about their own input state, and every
                    // authority exercised after it came from a grant a human
                    // approved on a consent card naming this principal and
                    // this realm. A client that provokes the press gains
                    // timing, never authority.
                    //
                    // 5b is never exempted, and the order is what says so: a
                    // prompt up means the human is answering a security
                    // question, and a principal that could focus or fullscreen
                    // over its own pending card would be arranging the
                    // decision it is waiting on. (`ConsentGate` also consumes
                    // the chord before the attention hook sees it, so a window
                    // cannot open while a prompt is up -- but a window opened
                    // *before* the prompt went up must still meet
                    // `consent_held`, and only 5b-before-5c gives that answer.)
                    // The layout-only restriction is inside `exempt` (which
                    // takes the kind) rather than a `match` arm here: it is the
                    // sharpest claim this mechanism makes and it needs one home
                    // with one test reading it, not an arm whose widening the
                    // whole suite tolerated.
                    exemption = env.attention.borrow().exempt(req.principal, &req.kind, now);
                    if exemption.is_none() {
                        break 'decide Err(Denial::Refuse(Refuse::code(Refusal::Preempted)));
                    }
                }
            }
            // Step 5d, the rate constraint -- the final gate, so a token
            // is spent iff the use is otherwise admitted. A connection that was
            // looked up under this row took its token before that.
            let paid = matches!(&req.kind, UseKind::Egress(EgressAsk {
                looked_up: Some(looked_up), ..
            }) if looked_up.under == allowed.grant_id);
            let state = self.states.entry(req.grant_wire_id).or_default();
            let bucket = state
                .bucket
                .get_or_insert_with(|| TokenBucket::full(allowed.max_event_rate, now));
            let walk = match req.kind {
                UseKind::ObserveTree { .. } | UseKind::RequestRows(_) => state.walks.check(now),
                _ => Ok(()),
            };
            let token = if let Err(retry_after_ms) = walk {
                // Before the bucket: a refused use spends no token.
                Err(retry_after_ms)
            } else if paid {
                Ok(())
            } else {
                bucket.take(allowed.max_event_rate, now)
            };
            match token {
                Ok(()) if matches!(req.kind, UseKind::Egress(_)) && reached.is_none() => {
                    Err(Denial::Unresolved {
                        grant: allowed.grant_id,
                    })
                }
                Ok(()) => Ok(allowed),
                Err(retry_after_ms) => {
                    break 'decide Err(Denial::Refuse(Refuse::rate_limited(retry_after_ms)))
                }
            }
        };

        // The single decision funnel: everything below either voices the
        // refusal (one emission site) or performs the admitted operation.
        // The flight recorder (P1.4.5) hooks exactly here.
        let allowed = match decision {
            Err(Denial::Refuse(refuse)) => {
                let voiced =
                    self.voice_refusal(req.grant_wire_id, verb, refuse, coalescible, now, send)?;
                return Ok(UseOutcome::Refused {
                    code: refuse.code,
                    voiced,
                    reach: refuse.reach,
                });
            }
            Err(Denial::Unresolved { grant }) => {
                // Once: a lookup that had no answer is not asked for again.
                let connect = match &req.kind {
                    UseKind::Egress(ask) if ask.looked_up.is_none() => {
                        (env.connect)(grant, &ask.endpoint, Onward::LookUp)
                    }
                    _ => None,
                };
                return match connect {
                    Some(connect) => Ok(UseOutcome::Resolving { grant, connect }),
                    None => self.refuse_unconnected(req.grant_wire_id, now, send),
                };
            }
            Err(Denial::Stale {
                grant,
                act,
                current_epoch,
                retry_after_epoch,
                cause,
                counts,
            }) => {
                self.voice_stale(
                    req.grant_wire_id,
                    verb,
                    act.node,
                    current_epoch,
                    retry_after_epoch,
                    send,
                )?;
                return Ok(UseOutcome::Stale {
                    grant,
                    node: act.node,
                    expected_epoch: act.expected_epoch,
                    current_epoch,
                    retry_after_epoch,
                    cause,
                    counts,
                });
            }
            // No terminal: the connection closes on this outcome, as on
            // observe_tree's version ahead. Nothing was spent.
            Err(Denial::EpochAhead {
                grant,
                expected_epoch,
            }) => {
                return Ok(UseOutcome::Fatal {
                    grant,
                    violation: UseViolation::EpochAhead { expected_epoch },
                    spent_once: false,
                    attention_claimed: false,
                });
            }
            Ok(allowed) => allowed,
        };

        // Step 6, admission. Commit before the operation: single-use
        // authority is consumed by the admitted use even if the server
        // fails it below (`internal`) -- fail-closed, never
        // authority-expanding (the grant table's documented decision).
        let spent_once = grants.commit_use(allowed.grant_id);
        // **The window is claimed here, at admission, and nowhere else.** Not
        // at the gate, because a use the bucket then refused would have burnt
        // the human's press for nothing; and not unconditionally, because
        // `exemption` is `Some` only when 5c really did find the human's hand
        // on the target and really did suppress the refusal. A use that needed
        // no exemption (`owns_target` false) leaves the window open for the one
        // that does. Same rule, and the same reason, as "a refused use never
        // burns a `once`".
        let attention_claimed = match exemption.take() {
            Some(exemption) => {
                env.attention.borrow_mut().claim(exemption);
                true
            }
            None => false,
        };
        if let Some(state) = self.states.get_mut(&req.grant_wire_id) {
            state.clear_mutes();
        }

        match req.kind {
            UseKind::Capture => {
                let rendered = match live_view(env.realm_view) {
                    // A `node:` grant keeps its subtree's rectangles and
                    // nothing else, less the pixels the tree does not
                    // describe (`RealmViewFrame::undescribed`).
                    Some(view) => {
                        let keep = scope.as_ref().map(|scope| match view.undescribed {
                            Some(drawn) => capture::Kept {
                                rects: scope.rects(),
                                except: scope.drawn_into(drawn),
                            },
                            None => capture::Kept::default(),
                        });
                        capture::render_frame(view, keep.as_ref())
                    }
                    // Unreachable: the chain refused `no_surface` above at
                    // the same `now`. Surface typed and fail-closed --
                    // never a panic, never a fabricated frame.
                    None => Err(capture::CaptureError::DegenerateView {
                        width: 0,
                        height: 0,
                    }),
                };
                match rendered {
                    Ok((frame, digest)) => {
                        // Exactly one terminal per capture, in request
                        // order: the frame, with its fresh sealed memfd
                        // riding SCM_RIGHTS. The server's copy of the fd
                        // drops with `frame` after the send.
                        send(&frame.encode(req.facet_id), Some(frame.fd.as_fd()))?;
                        Ok(UseOutcome::Admitted {
                            grant: allowed.grant_id,
                            // B1: the delivered observation, identified by
                            // the digest the copy path computed over the
                            // very bytes just sent.
                            frame: Some(ObservedFrame {
                                width: frame.width,
                                height: frame.height,
                                stride: frame.stride,
                                bytes: u64::from(frame.stride) * u64::from(frame.height),
                                digest,
                            }),
                            tree: None,
                            spent_once,
                            attention_claimed,
                        })
                    }
                    Err(err) => {
                        // Post-admission server-side failure: the IDL's
                        // `internal`, recoverable, uncoalesced (a capture
                        // terminal is never coalesced).
                        tracing::warn!(%err, "capture failed after admission; refusing internal");
                        let voiced = self.voice_refusal(
                            req.grant_wire_id,
                            verb,
                            Refuse::code(Refusal::Internal),
                            false,
                            now,
                            send,
                        )?;
                        Ok(UseOutcome::Refused {
                            code: Refusal::Internal,
                            voiced,
                            reach: None,
                        })
                    }
                }
            }
            UseKind::ObserveTree { since_version } => {
                // P2.1.6, P2.2.4: the reply the view's slot answers for this
                // object's `since_version` -- the tree whole, or a delta
                // against the one it holds. `None` is unreachable: the chain
                // refused `no_surface` above at the same `now`, from the same
                // liveness answer this was resolved behind, and the embedder
                // hands every `observe_tree` its object's record. Surfaced as
                // `internal`, never a fabricated tree.
                let served = match (env.realm_tree, env.tree_observer) {
                    (Some(slot), Some(observer)) => {
                        semantic::render_tree(slot, since_version, observer, allowed.node)
                    }
                    _ => Err(semantic::ServeTreeError::Io(std::io::Error::other(
                        "observe_tree admitted with no live view or no observer record",
                    ))),
                };
                match served {
                    Ok(served) => {
                        if let Some(state) = self.states.get_mut(&req.grant_wire_id) {
                            state.walks.charge(served.walked, now);
                        }
                        // Exactly one terminal per request, in request
                        // order: the tree, in its fresh sealed memfd. The
                        // server's copy of the fd drops with `served`.
                        let ready = &served.ready;
                        send(&ready.encode(req.facet_id), Some(ready.fd.as_fd()))?;
                        Ok(UseOutcome::Admitted {
                            grant: allowed.grant_id,
                            frame: None,
                            // B1: the delivered payload, identified by the
                            // digest taken over the very bytes just sent.
                            tree: Some(ObservedTree {
                                bytes: u64::from(ready.size),
                                version: ready.version,
                                base_version: served.base,
                                digest: served.digest,
                            }),
                            spent_once,
                            attention_claimed,
                        })
                    }
                    // A version the view never had: the IDL's fatal
                    // `invalid_argument`, decided only now, after the chain
                    // admitted the use, so a holder the chain refuses learns
                    // nothing about the view's clock. No terminal: the
                    // connection closes, which the embedder does on this
                    // outcome.
                    Err(semantic::ServeTreeError::Ahead(ahead)) => Ok(UseOutcome::Fatal {
                        grant: allowed.grant_id,
                        violation: UseViolation::TreeVersionAhead {
                            since_version: ahead.since_version,
                        },
                        spent_once,
                        attention_claimed,
                    }),
                    Err(semantic::ServeTreeError::Io(err)) => {
                        tracing::warn!(%err, "observe_tree failed after admission; refusing internal");
                        let voiced = self.voice_refusal(
                            req.grant_wire_id,
                            verb,
                            Refuse::code(Refusal::Internal),
                            false,
                            now,
                            send,
                        )?;
                        Ok(UseOutcome::Refused {
                            code: Refusal::Internal,
                            voiced,
                            reach: None,
                        })
                    }
                }
            }
            UseKind::Pointer(_)
            | UseKind::Text(_)
            | UseKind::ClickNode(_)
            | UseKind::RevealNode(_)
            | UseKind::TypeInto(..) => {
                // **The realm comes from the grant row**, exactly as it does
                // for the layout arms below and never from the wire (no
                // actuator request carries a realm argument). `None` is
                // unreachable past step 3 and is surfaced as the IDL's
                // `internal` rather than defaulting to some realm the grant
                // does not name -- the fail-closed direction, and the same
                // shape the layout arm and the unreachable capture readback
                // failure take.
                let Some(realm) = env.grant_realm else {
                    tracing::warn!("actuation admitted with no grant realm; refusing internal");
                    let voiced = self.voice_refusal(
                        req.grant_wire_id,
                        verb,
                        Refuse::code(Refusal::Internal),
                        coalescible,
                        now,
                        send,
                    )?;
                    return Ok(UseOutcome::Refused {
                        code: Refusal::Internal,
                        voiced,
                        reach: None,
                    });
                };
                // Realm-view coordinates outside the view are clamped,
                // not refused (IDL vitrin_actuator_pointer; conventions
                // §6.3 lists it legal-but-noteworthy). **To the granted
                // realm's own view**: `env.realm_view` is resolved by realm
                // id (WS-E.1.3), so the bound the coordinates are clamped
                // into is the one belonging to the realm this event is about,
                // not whatever the output happens to be showing.
                let mut deliver = Vec::with_capacity(3);
                match req.kind {
                    UseKind::Pointer(kind) | UseKind::Text(kind) => {
                        let kind = clamp_to_view(kind, live_view(env.realm_view));
                        // A `node:` grant's button and scroll land where this
                        // grant last moved the pointer, which 5a' found inside
                        // the subtree now: the principal's pointer is moved by
                        // its other grants on this realm too, so the point is
                        // put back first rather than assumed to be still
                        // there. Its move, once admitted, is that point.
                        if scope.is_some() {
                            let state = self.states.entry(req.grant_wire_id).or_default();
                            match kind {
                                SeatInputKind::Motion { x, y } => {
                                    state.node_point = Some((x, y));
                                }
                                SeatInputKind::Button { .. } | SeatInputKind::Scroll { .. } => {
                                    if let Some((x, y)) = state.node_point {
                                        deliver.push(SeatInputKind::Motion { x, y });
                                    }
                                }
                                _ => {}
                            }
                        }
                        deliver.push(kind);
                    }
                    // P2.3.2: the click lands at the point 5a'' judged, the
                    // centre of the node's view rectangle, as one admitted
                    // use: move, press, release. The pointer stays there, and
                    // under a `node:` grant that is the point a later button
                    // or scroll on this grant lands on.
                    UseKind::ClickNode(_) => {
                        if let Some((x, y)) = click_point {
                            if scope.is_some() {
                                self.states.entry(req.grant_wire_id).or_default().node_point =
                                    Some((x, y));
                            }
                            deliver.extend([
                                SeatInputKind::Motion { x, y },
                                SeatInputKind::Button {
                                    button: BTN_LEFT,
                                    state: ButtonState::Pressed,
                                },
                                SeatInputKind::Button {
                                    button: BTN_LEFT,
                                    state: ButtonState::Released,
                                },
                            ]);
                        }
                    }
                    // P2.3.2: 5a'' found the node focused; the text goes where
                    // focus is, which is the node.
                    UseKind::TypeInto(_, text) => deliver.push(SeatInputKind::Text { text }),
                    // P2.3.9: the shim is handed back its own name for the
                    // node. A node that has none, or shares it, cannot be
                    // named, so nothing is delivered: the use is admitted
                    // all the same, because the grant covered it and the
                    // node was as observed.
                    UseKind::RevealNode(act) => {
                        if let Some(key) = env.realm_tree.and_then(|slot| slot.source_key(act.node))
                        {
                            deliver.push(SeatInputKind::RevealNode {
                                source_key: key.to_vec(),
                            });
                        }
                    }
                    // The arm admits only the five actuation kinds above.
                    _ => {}
                }
                // B2: the origin tag is bound here, at the single
                // admitted-actuation intake -- the delivery sink (and
                // through it the router, shim seat, and app) sees exactly
                // who caused this event, and which realm it is for.
                for kind in deliver {
                    (env.actuations)(realm, SeatInput::emulated(kind));
                }
                Ok(UseOutcome::Admitted {
                    grant: allowed.grant_id,
                    tree: None,
                    // An actuation delivers no observation to identify.
                    frame: None,
                    spent_once,
                    attention_claimed,
                })
            }
            UseKind::LayoutFocus | UseKind::LayoutArrange(_) => {
                // The realm comes from the **grant row**, resolved by the
                // caller, never from the wire: neither layout request
                // carries a realm argument, so a holder can only move the
                // realm the human saw named on its consent prompt.
                //
                // `None` is unreachable past step 3 (a missing row was
                // refused `not_granted`) and is surfaced as the IDL's
                // `internal` rather than a panic or a silent drop, exactly
                // as the capture path's unreachable readback failure is.
                let Some(realm) = env.grant_realm else {
                    tracing::warn!("layout use admitted with no grant realm; refusing internal");
                    let voiced = self.voice_refusal(
                        req.grant_wire_id,
                        verb,
                        Refuse::code(Refusal::Internal),
                        coalescible,
                        now,
                        send,
                    )?;
                    return Ok(UseOutcome::Refused {
                        code: Refusal::Internal,
                        voiced,
                        reach: None,
                    });
                };
                let act = match req.kind {
                    UseKind::LayoutFocus => LayoutAct::Focus {
                        realm: realm.clone(),
                    },
                    UseKind::LayoutArrange(mode) => LayoutAct::Arrange {
                        realm: realm.clone(),
                        mode,
                    },
                    // The outer match already narrowed to these two.
                    _ => unreachable!("layout arm reached with a non-layout kind"),
                };
                (env.layout)(act);
                Ok(UseOutcome::Admitted {
                    grant: allowed.grant_id,
                    tree: None,
                    // A layout act delivers no observation to identify.
                    frame: None,
                    spent_once,
                    attention_claimed,
                })
            }
            UseKind::Launch => {
                // **The template comes from the grant row**, exactly as the
                // realm of an actuation and of a layout act does, and never
                // from the wire: `launch` carries no arguments at all, so a
                // holder can only ever start the template the human saw
                // named on its consent card. `None` is unreachable past
                // step 3 and is surfaced as `internal` rather than guessing
                // a realm to fork.
                let Some(realm) = env.grant_realm else {
                    tracing::warn!("launch admitted with no grant realm; refusing internal");
                    let voiced = self.voice_refusal(
                        req.grant_wire_id,
                        verb,
                        Refuse::code(Refusal::Internal),
                        false,
                        now,
                        send,
                    )?;
                    return Ok(UseOutcome::Refused {
                        code: Refusal::Internal,
                        voiced,
                        reach: None,
                    });
                };
                match (env.launch)(LaunchAsk {
                    template: realm,
                    principal: req.principal,
                    grant: allowed.grant_id,
                }) {
                    Ok(minted) => {
                        // Exactly one terminal per launch, in request order,
                        // never coalesced -- the reply-bearing pairing a
                        // capture's `frame_ready` obeys. The id is a
                        // `MintedRealmId`, so the *only* string that can
                        // appear here came out of the realm registry.
                        let event = launcher::events::Launched {
                            realm: minted.as_realm_id().to_string(),
                        };
                        send(&event.encode(req.facet_id), None)?;
                        Ok(UseOutcome::Admitted {
                            grant: allowed.grant_id,
                            tree: None,
                            // A launch delivers no observation to identify.
                            // Deliberately not the new realm's first frame:
                            // launching confers nothing over what was
                            // launched (IDL `launched`).
                            frame: None,
                            spent_once,
                            attention_claimed,
                        })
                    }
                    // Post-admission, and both are the IDL's own codes for
                    // this operation: `capacity` is a policy answer about
                    // the deployment, `internal` a spawn failure the core
                    // did not choose. Never coalesced -- a terminal that
                    // coalesced away would leave the client waiting forever.
                    Err(refusal) => {
                        let code = match refusal {
                            LaunchRefusal::Capacity => Refusal::Capacity,
                            LaunchRefusal::Internal => Refusal::Internal,
                        };
                        tracing::warn!(?code, "launch admitted but no realm was created");
                        let voiced = self.voice_refusal(
                            req.grant_wire_id,
                            verb,
                            Refuse::code(code),
                            false,
                            now,
                            send,
                        )?;
                        Ok(UseOutcome::Refused {
                            code,
                            voiced,
                            reach: None,
                        })
                    }
                }
            }
            // P2.5.7: there is nothing to deliver yet. Whether there is
            // anything to ask the app, and the asking, are the runtime's:
            // neither is a judgement.
            UseKind::RequestRows(ask) => Ok(UseOutcome::Asking {
                grant: allowed.grant_id,
                rows: ask.id,
                node: allowed.node,
                spent_once,
            }),
            // P2.7.3 (issue #197). An app's connection is held by the proxy
            // that asked, so telling it is the whole answer. A principal's
            // is made by the proxy now, and its terminal follows.
            UseKind::Egress(ask) => {
                let onward = match reached {
                    Some(Ok(addresses)) => Onward::Connect(addresses),
                    Some(Err(reason)) => Onward::Nowhere(reason),
                    // Not admitted at 5d without one of the two.
                    None => Onward::Nowhere(Failure::ResolutionFailed),
                };
                let connect = (env.connect)(allowed.grant_id, &ask.endpoint, onward);
                if let EgressAsker::Realm(_) = ask.asker {
                    return Ok(UseOutcome::Admitted {
                        grant: allowed.grant_id,
                        tree: None,
                        frame: None,
                        spent_once,
                        attention_claimed,
                    });
                }
                match connect {
                    Some(connect) => Ok(UseOutcome::Connecting {
                        grant: allowed.grant_id,
                        connect,
                        spent_once,
                    }),
                    None => self.refuse_unconnected(req.grant_wire_id, now, send),
                }
            }
            // **The arm that waits on a human** (issue #343): a designation
            // raises a card, and its terminal is not produced here.
            //
            // Step 6 has already run, so the `once` rung is spent, the rate
            // token is taken and the coalescing marks are cleared -- exactly
            // as they would be for a synchronous admission, at the same
            // instant, because the admission *is* the same admission. What
            // differs is only when the answer arrives.
            UseKind::Designate(ask) => {
                // `names_a_realm` is true for this kind, so the realm is
                // populated by the same resolution the layout and launch
                // arms use. Its absence is a core bug, not a client one.
                let Some(realm) = env.grant_realm else {
                    tracing::error!(
                        ?verb,
                        "a designation reached the sink with no realm resolved; refusing internal"
                    );
                    let voiced = self.voice_refusal(
                        req.grant_wire_id,
                        verb,
                        Refuse::code(Refusal::Internal),
                        false,
                        now,
                        send,
                    )?;
                    return Ok(UseOutcome::Refused {
                        code: Refusal::Internal,
                        voiced,
                        reach: None,
                    });
                };
                match (env.designate)(DesignateAsk {
                    realm,
                    principal: req.principal,
                    grant: allowed.grant_id,
                    facet_id: req.facet_id,
                    grant_wire_id: req.grant_wire_id,
                    ask,
                    spent_once,
                    deadline: now + PICKER_DEADLINE,
                }) {
                    Ok(designation) => Ok(UseOutcome::Owed {
                        grant: allowed.grant_id,
                        designation,
                        expires_in_ms: PICKER_DEADLINE.as_millis().min(u128::from(u32::MAX)) as u32,
                        spent_once,
                        attention_claimed,
                    }),
                    // No card went up, so the terminal IS produced in this
                    // same dispatch, and the client is answered exactly once.
                    // **Which voice produces it depends on which refusal it
                    // is**, and the split is the IDL's, not a convenience.
                    //
                    // `vitrin_powerbox.refusal` is the *picker's* terminal
                    // vocabulary, sent on the facet by whatever raises and
                    // dismisses a card. Building one here would put a second
                    // terminal voice inside the chokepoint, and
                    // `single_enforcement_path_is_grep_provable` counts
                    // refusal-event construction sites precisely so that a
                    // second one cannot appear unnoticed. So the sink sends it
                    // and reports [`DesignateRefusal::Answered`], and this arm
                    // voices nothing -- see that variant's docs for why
                    // `capacity` was the wrong home for those conditions.
                    Err(DesignateRefusal::Answered) => {
                        // The chain admitted this use: the rung was spent, the
                        // rate token taken, the attention window claimed. What
                        // the mechanism then answered is a facet-level fact
                        // the journal records at the sink. Reporting
                        // `Admitted` here rather than a refusal keeps those
                        // admission facts on the line that owns them --
                        // `an_owed_outcome_reports_the_same_admission_facts_a_synchronous_one_does`
                        // is the same argument for the `Owed` arm.
                        //
                        // `frame: None`: a designation delivers no
                        // observation, and this one delivered nothing at all.
                        Ok(UseOutcome::Admitted {
                            grant: allowed.grant_id,
                            tree: None,
                            frame: None,
                            spent_once,
                            attention_claimed,
                        })
                    }
                    // A verb served with no mechanism behind it. Loud, because
                    // it is a deployment error rather than an answer the human
                    // or the policy gave.
                    Err(DesignateRefusal::Unavailable) => {
                        tracing::warn!(
                            ?verb,
                            "a designation was admitted but this deployment has no picker; \
                             refusing internal"
                        );
                        let code = Refusal::Internal;
                        let voiced = self.voice_refusal(
                            req.grant_wire_id,
                            verb,
                            Refuse::code(code),
                            false,
                            now,
                            send,
                        )?;
                        Ok(UseOutcome::Refused {
                            code,
                            voiced,
                            reach: None,
                        })
                    }
                }
            }
        }
    }

    /// The IDL's answer for a connection no proxy could take on: `internal`,
    /// the mechanism that is not there.
    fn refuse_unconnected<F>(
        &mut self,
        grant_wire_id: u32,
        now: Instant,
        send: &mut F,
    ) -> Result<UseOutcome, TransportError>
    where
        F: FnMut(&[u8], Option<BorrowedFd<'_>>) -> Result<(), TransportError>,
    {
        tracing::warn!("no egress proxy could take a connection on; refusing internal");
        let refuse = Refuse::code(Refusal::Internal);
        let voiced = self.voice_refusal(grant_wire_id, Verb::EGRESS, refuse, false, now, send)?;
        Ok(UseOutcome::Refused {
            code: refuse.code,
            voiced,
            reach: None,
        })
    }

    /// Refuse a use that was admitted and then could not be carried out: a
    /// connection (P2.7.3) whose grant died while the proxy was connecting
    /// (`revoked`, `expired`), or whose proxy did (`internal`), or rows whose
    /// grant died while the app was asked (P2.5.7). Never coalesced: it is
    /// that request's one terminal.
    pub fn refuse_admitted<F>(
        &mut self,
        grant_wire_id: u32,
        verb: Verb,
        code: Refusal,
        now: Instant,
        send: &mut F,
    ) -> Result<(), TransportError>
    where
        F: FnMut(&[u8], Option<BorrowedFd<'_>>) -> Result<(), TransportError>,
    {
        let refuse = Refuse::code(code);
        self.voice_refusal(grant_wire_id, verb, refuse, false, now, send)
            .map(drop)
    }

    /// Give an admitted `request_rows` its terminal (P2.5.7).
    ///
    /// **The use is judged at its two ends.** The app had time to answer, so
    /// what it hands over is delivered only if the grant still stands
    /// (`standing`, read now) and still reaches the container in the tree the
    /// view has now (`tree`, `None` once the view lost its surface). An answer
    /// that says the app hands nothing over is about that container too, so it
    /// gives way to `gone` in the same way.
    ///
    /// The one site that builds a `rows_ready`, as [`Self::enforce_use`] is the
    /// one that lets a tree out.
    pub fn settle_rows(
        &mut self,
        asked: &AskedRows,
        end: RowsEnd,
        standing: ConnectionStanding,
        tree: Option<&semantic::TreeSlot>,
        now: Instant,
    ) -> SettledRows {
        let end = match (standing, end) {
            (_, RowsEnd::Denied(code)) => RowsEnd::Denied(code),
            (ConnectionStanding::Expired, _) => RowsEnd::Denied(Refusal::Expired),
            (ConnectionStanding::Revoked, _) => RowsEnd::Denied(Refusal::Revoked),
            (
                ConnectionStanding::Stands { .. },
                RowsEnd::Ready(_) | RowsEnd::Unavailable(RowsFailure::NotOffered),
            ) if !tree.is_some_and(|slot| slot.reaches(asked.scope, asked.range.node)) => {
                RowsEnd::Unavailable(RowsFailure::Gone)
            }
            (ConnectionStanding::Stands { .. }, end) => end,
        };
        let outcome = end.label();
        let cookie = asked.cookie;
        let mut settled = SettledRows {
            frame: Vec::new(),
            fd: None,
            outcome,
            delivered: None,
        };
        match end {
            RowsEnd::Ready(rows) => {
                if let Some(state) = self.states.get_mut(&asked.grant_wire_id) {
                    state.walks.charge(rows.cost as usize, now);
                }
                let version = tree.map_or(0, semantic::TreeSlot::epoch);
                let tree = ObservedTree {
                    bytes: u64::from(rows.size),
                    version,
                    base_version: None,
                    digest: rows.digest,
                };
                settled.delivered = Some((rows.rows, tree));
                let ready = view::events::RowsReady {
                    cookie,
                    fd: rows.fd,
                    size: rows.size,
                    version,
                };
                settled.frame = ready.encode(asked.facet_id);
                settled.fd = Some(ready.fd);
            }
            RowsEnd::Unavailable(reason) => {
                settled.frame =
                    view::events::RowsUnavailable { cookie, reason }.encode(asked.facet_id);
            }
            RowsEnd::Denied(code) => {
                let mut said = |frame: &[u8], _: Option<BorrowedFd<'_>>| {
                    settled.frame = frame.to_vec();
                    Ok(())
                };
                let verb = Verb::OBSERVE;
                let _ = self.refuse_admitted(asked.grant_wire_id, verb, code, now, &mut said);
            }
        }
        settled
    }

    /// The single site where every `vitrin_grant.refused` is built and
    /// sent -- one refusal voice (IDL). For coalescible refusals (the two
    /// actuations and the two layout requests -- see
    /// [`UseKind::coalescible`]) it applies the delivery classification's
    /// two MAY-bounds and returns whether the event was actually voiced;
    /// refusals of the reply-bearing requests (capture and launch) are
    /// always voiced, because a terminal that coalesced away would leave
    /// the client waiting forever. Defensively re-enforces the IDL
    /// invariant that `retry_after_ms` is nonzero only for
    /// `rate_limited`, in release builds too.
    ///
    /// **This function is one voice for all six of the IDL's use
    /// classes.** `vitrin_grant.refusal` enumerates capture, actuation,
    /// launch, the layout verbs, **designation** and **egress**, and
    /// [`UseKind`] now has a variant for every one of them: P2.6.5's and
    /// P2.7.2's facets reached the wire before this core had a dispatch
    /// arm for their mints, so a conformant version-2 client that minted a
    /// powerbox or an egress facet was answered fatal `invalid_opcode` and
    /// disconnected, and no designation or egress refusal could be built
    /// here because no such use could be decoded at all. Issue #322 closed
    /// that: both mints and all three facet requests dispatch, and their
    /// authority answer arrives through this one voice like every other.
    ///
    /// An egress or a designation refusal can also come after the admission
    /// that owed its terminal ([`Self::refuse_admitted`]), and it
    /// comes through here all the same.
    ///
    /// That count read **four** until issue #322 and **five** before that,
    /// and why is worth keeping: the five was written here on the egress
    /// branch (P2.7.2) while `designate_file` (P2.6.5) was landing on a
    /// parallel one, so the IDL enumeration this comment restates had
    /// itself omitted designation. Restating a normative list is only ever
    /// as sound as the list -- which is why the number is spelled out here
    /// rather than left as "every class `UseKind` does not cover".
    fn voice_refusal<F>(
        &mut self,
        grant_wire_id: u32,
        verb: Verb,
        refuse: Refuse,
        coalescible: bool,
        now: Instant,
        send: &mut F,
    ) -> Result<bool, TransportError>
    where
        F: FnMut(&[u8], Option<BorrowedFd<'_>>) -> Result<(), TransportError>,
    {
        let retry_after_ms = if refuse.code == Refusal::RateLimited {
            // The bucket's hint is already >= 1; keep the floor explicit
            // so the invariant survives refactors of the hint math.
            refuse.retry_after_ms.max(1)
        } else {
            if refuse.retry_after_ms != 0 {
                tracing::warn!(
                    code = ?refuse.code,
                    retry_after_ms = refuse.retry_after_ms,
                    "nonzero retry_after_ms on a non-rate_limited refusal; \
                     zeroing it (IDL vitrin_grant.refused invariant)"
                );
            }
            0
        };
        if coalescible {
            let state = self.states.entry(grant_wire_id).or_default();
            let suppressed = if refuse.code == Refusal::RateLimited {
                // At most one refused(rate_limited) per grant per
                // bucket-refill window: the window ends when the next
                // whole token accrues -- exactly the retry hint.
                let muted = state.rate_muted_until.is_some_and(|until| now < until);
                if !muted {
                    state.rate_muted_until =
                        Some(now + Duration::from_millis(u64::from(retry_after_ms)));
                }
                muted
            } else {
                // At most one refused per grant per (verb, code) pair
                // until a subsequent request on that grant succeeds.
                !state
                    .muted_pairs
                    .insert((verb.bits(), refuse.code.to_wire()))
            };
            if suppressed {
                return Ok(false);
            }
        }
        let event = grant::events::Refused {
            verb,
            code: refuse.code,
            retry_after_ms,
        };
        send(&event.encode(grant_wire_id), None)?;
        Ok(true)
    }

    /// The single site where `vitrin_grant.stale` is built and sent (P2.3.2):
    /// the compare-and-swap's answer to a node-addressed actuation the grant
    /// authorized and the core did not perform. **Never coalesced**, unlike
    /// [`Self::voice_refusal`]'s actuation refusals: each one names the
    /// node of one fire-and-forget request the agent cannot otherwise tell
    /// was dropped, and an agent that syncs after its actuations must hear
    /// of every one. `retry_after_epoch` is the comparison's: nonzero only
    /// for a target in transition (P2.3.4).
    fn voice_stale<F>(
        &mut self,
        grant_wire_id: u32,
        verb: Verb,
        node: u32,
        current_epoch: u32,
        retry_after_epoch: u32,
        send: &mut F,
    ) -> Result<(), TransportError>
    where
        F: FnMut(&[u8], Option<BorrowedFd<'_>>) -> Result<(), TransportError>,
    {
        let event = grant::events::Stale {
            verb,
            node_id: node,
            current_epoch,
            retry_after_epoch,
        };
        send(&event.encode(grant_wire_id), None)
    }
}

/// The realm view, iff it is live (present with nonzero dimensions) --
/// the single predicate behind both the `no_surface` judgement and the
/// capture/clamp source, so the two can never drift.
fn live_view<'v, 'p>(view: Option<&'v RealmViewFrame<'p>>) -> Option<&'v RealmViewFrame<'p>> {
    view.filter(|v| v.width > 0 && v.height > 0)
}

/// A `node:` grant's reach in the grant's realm's view now (P2.2.6): the
/// view's tree, the surface's placement and the view's size, from the same
/// `env` the use is performed against.
///
/// Nothing, while other text names the node than when the grant was asked
/// for ([`semantic::TreeSlot::still_names`]): the human approved it for that
/// text, and an app draws another row into the same objects.
fn node_scope<'a>(target: NodeTarget, env: &UseEnv<'a>) -> NodeScope<'a> {
    let view = live_view(env.realm_view);
    let slot = env.realm_tree.filter(|slot| slot.still_names(target));
    NodeScope::of(
        slot.and_then(semantic::TreeSlot::index),
        target.selector,
        view.and_then(|v| v.surface),
        view.map_or((0, 0), |v| (v.width, v.height)),
    )
}

/// Whether every character of `text` lands where its first one does, as far
/// as the core can tell (IDL `vitrin_actuator_text.type`, node scope).
///
/// Focus is judged once for the whole string, so under a `node:` grant
/// nothing in it may follow a key that can move focus. A tab is delivered as
/// Tab, whose purpose is to leave the element, so it is refused anywhere. A
/// newline is delivered as Return, which acts on the focused element: allowed
/// as the last character, where nothing follows it, and refused before that.
fn text_stays_put(text: &str) -> bool {
    let body = text.strip_suffix('\n').unwrap_or(text);
    !body.contains('\n') && !text.contains('\t')
}

/// Linux evdev `BTN_LEFT`, the primary button `click_node` clicks (IDL).
const BTN_LEFT: u32 = 0x110;

/// **The compare-and-swap** (P2.3.2; C3): the one place in the core where a
/// node-addressed actuation's `expected_epoch` is compared with anything.
/// Called from exactly one site, step 5a'' of [`Chokepoint::enforce_use`].
///
/// The act is performed iff the view's tree holds the node now **and** the
/// node's epoch is at most `expected_epoch` **and** the node offers the act
/// what it needs: a point in the view to click, or the tree's one focus to
/// type into (a `reveal_node` needs neither). A node's epoch ([`semantic::TreeSlot::node_epoch`], P2.3.1) is
/// the view epoch at which it last changed in a way PRD Doc 2 §7 lists, and
/// never below the view's last geometry or stacking change; it is `None` for
/// a node the tree does not hold, which no expected epoch matches.
///
/// `expected_epoch` above the view's epoch names an epoch the view never
/// had: [`Cas::Ahead`], fatal. It is judged first, because the comparison
/// below would otherwise *accept* it -- every node's epoch is at most the
/// view's -- and a client that sent `u32::MAX` would have turned the
/// compare-and-swap off.
///
/// A stale answer carries the view's epoch now, which is at least
/// `expected_epoch` by the check above, and which `observe_tree` would
/// serve at this moment.
fn compare_and_swap(act: NodeAct, need: NodeNeed, env: &UseEnv<'_>) -> Cas {
    // Every realm with a scene has a slot, and step 5a refused one without a
    // live view, so `None` is unreachable here. Fail closed: not performed,
    // and never fatal for an epoch the client may well have been served.
    // With no view epoch to report, the client's own is the one value that
    // keeps the event's "at least expected_epoch" promise.
    let Some(slot) = env.realm_tree else {
        return Cas::Stale {
            current_epoch: act.expected_epoch,
            retry_after_epoch: 0,
            cause: Moved::gone(),
            counts: InvalidationCounts::default(),
        };
    };
    let view_epoch = slot.epoch();
    if act.expected_epoch > view_epoch {
        return Cas::Ahead;
    }
    // A node in transition is refused whatever its epoch, and every stale
    // answer about it names when it is expected to settle (P2.3.4).
    let settle = slot.settle_epoch(act.node);
    // Why, for the flight recorder alone (P2.3.7): read once the answer is
    // stale, and never part of deciding it.
    let stale = |cause: fn(Moved) -> Moved| Cas::Stale {
        current_epoch: view_epoch,
        retry_after_epoch: settle.unwrap_or(0),
        cause: cause(slot.stale_cause(act.node, act.expected_epoch)),
        counts: slot.invalidation_counts(),
    };
    let moved: fn(Moved) -> Moved = |m| m;
    match slot.node_epoch(act.node) {
        Some(own) if own <= act.expected_epoch => {}
        _ => return stale(moved),
    }
    if settle.is_some() {
        return stale(moved);
    }
    let Some(tree) = slot.tree() else {
        return stale(moved);
    };
    match need {
        NodeNeed::Point => {
            let view = live_view(env.realm_view);
            let rect = semantic::node_rect(
                tree,
                act.node,
                view.and_then(|v| v.surface),
                view.map_or((0, 0), |v| (v.width, v.height)),
            );
            match rect {
                // The centre, in whole pixels: inside the rectangle for
                // every nonempty size, so the click is on the node.
                Some(r) => Cas::Current {
                    point: Some((f64::from(r.x + r.width / 2), f64::from(r.y + r.height / 2))),
                },
                None => stale(Moved::unpointable),
            }
        }
        NodeNeed::Focus => match slot.index().and_then(semantic::TreeIndex::focus) {
            Some(only) if only == act.node => Cas::Current { point: None },
            _ => stale(Moved::unfocused),
        },
        NodeNeed::Nothing => Cas::Current { point: None },
    }
}

/// The point [`clamp_to_view`] delivers a move to: the one formula both use,
/// so step 5a' judges the point that is delivered.
fn clamp_point(x: f64, y: f64, view: Option<&RealmViewFrame<'_>>) -> (f64, f64) {
    match view {
        Some(view) => (
            x.clamp(0.0, f64::from(view.width - 1)),
            y.clamp(0.0, f64::from(view.height - 1)),
        ),
        None => (x, y),
    }
}

/// Clamp an actuation's realm-view coordinates into the live view (IDL:
/// "coordinates outside the view are clamped"). Only motion carries
/// coordinates in version 1. The no-view arm passes through untouched:
/// unreachable for admitted actuations (the chain refused `no_surface`
/// at the same instant), kept total so the helper stays a pure function
/// of its inputs.
///
/// **The view is the granted realm's**, not the output's, and has been since
/// WS-E.1.3 made [`UseEnv::realm_view`] a function of the realm id: a grant
/// over a hidden realm clamps into that realm's own frame, and a grant over a
/// realm with no frame at all is refused `no_surface` before reaching here.
/// The two are the same *numbers* today, because there is one output and every
/// realm's view is composed at its size (`scene::realms`), but they are no
/// longer the same *source* — and only the source is this function's to get
/// right. Per-realm view **sizes** would be window-management geometry, which
/// PRD §5.1 keeps out of the core permanently.
fn clamp_to_view(kind: SeatInputKind, view: Option<&RealmViewFrame<'_>>) -> SeatInputKind {
    match kind {
        SeatInputKind::Motion { x, y } => {
            let (x, y) = clamp_point(x, y, view);
            SeatInputKind::Motion { x, y }
        }
        kind => kind,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    fn rate(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }

    // -- the use-classification predicates ----------------------------------

    /// Every [`UseKind`] variant's name, indexed by [`use_kind_name`]'s
    /// arms.
    ///
    /// The array is what makes the census in
    /// [`each_use_kind_answers_every_classification_predicate_as_documented`]
    /// binding rather than decorative: a new variant does not compile until
    /// it has an arm below, that arm has to index a new entry here (a
    /// constant index past the end of the array is a compile error, not a
    /// silent pass), and the census then fails until the table carries a row
    /// for the name. A hand-written list alone would let a new variant slip
    /// in unclassified -- which is the shape of the defect these tests
    /// exist to catch.
    const USE_KIND_NAMES: [&str; 13] = [
        "Capture",
        "ObserveTree",
        "Pointer",
        "Text",
        "Launch",
        "LayoutFocus",
        "LayoutArrange",
        "Designate",
        "Egress",
        "ClickNode",
        "TypeInto",
        "RevealNode",
        "RequestRows",
    ];

    /// Name one variant. **No wildcard arm, deliberately.**
    fn use_kind_name(kind: &UseKind) -> &'static str {
        match kind {
            UseKind::Capture => USE_KIND_NAMES[0],
            UseKind::ObserveTree { .. } => USE_KIND_NAMES[1],
            UseKind::Pointer(_) => USE_KIND_NAMES[2],
            UseKind::Text(_) => USE_KIND_NAMES[3],
            UseKind::Launch => USE_KIND_NAMES[4],
            UseKind::LayoutFocus => USE_KIND_NAMES[5],
            UseKind::LayoutArrange(_) => USE_KIND_NAMES[6],
            UseKind::Designate(_) => USE_KIND_NAMES[7],
            UseKind::Egress(_) => USE_KIND_NAMES[8],
            UseKind::ClickNode(_) => USE_KIND_NAMES[9],
            UseKind::TypeInto(..) => USE_KIND_NAMES[10],
            UseKind::RevealNode(_) => USE_KIND_NAMES[11],
            UseKind::RequestRows(_) => USE_KIND_NAMES[12],
        }
    }

    /// Three rows, from the sixth on, of `node`.
    fn rows_ask(node: u32) -> UseKind {
        UseKind::RequestRows(RowsAsk {
            id: RowsId(1),
            range: RowsRange {
                node,
                first: 5,
                count: 3,
            },
        })
    }

    /// Which of the six classification predicates hold for `kind`, in one
    /// fixed order, so a failure reads as a diff of predicate *names*.
    fn predicates_that_hold(kind: &UseKind) -> Vec<&'static str> {
        let mut held = Vec::new();
        for (name, answer) in [
            ("coalescible", kind.coalescible()),
            (
                "refused_by_a_vacant_realm",
                kind.refused_by_a_vacant_realm(),
            ),
            ("contends_for_attention", kind.contends_for_attention()),
            ("names_a_realm", kind.names_a_realm()),
            ("is_layout", kind.is_layout()),
            (
                "delivered_through_the_seat",
                kind.delivered_through_the_seat(),
            ),
        ] {
            if answer {
                held.push(name);
            }
        }
        held
    }

    /// **The direct check the exemptions have no other way to get.**
    ///
    /// Each of these predicates is a `matches!` over the variants, and before
    /// this test existed, deleting the `Designate` and `Egress` exemptions
    /// from [`UseKind::refused_by_a_vacant_realm`] was measured to leave every
    /// test in `principal` and in this module green -- documented behaviour
    /// with zero detection, which is the defect class issue #322 is about.
    ///
    /// So the predicate's answer is asserted **per variant, directly**: the
    /// only reachable check while a verb is unserved, and the one that
    /// stays exact when it is served. Each row lists EXACTLY the
    /// predicates that hold; a predicate absent from a row must answer
    /// false. The values restate the doc comment on each predicate, which
    /// is what makes them worth asserting -- a mutation to the `matches!`
    /// and its own doc comment disagree here.
    #[test]
    fn each_use_kind_answers_every_classification_predicate_as_documented() {
        let motion = SeatInputKind::Motion { x: 0.0, y: 0.0 };
        let typed = SeatInputKind::Text {
            text: "a".to_string(),
        };
        let actuation = [
            "coalescible",
            "refused_by_a_vacant_realm",
            "contends_for_attention",
            "names_a_realm",
            "delivered_through_the_seat",
        ];
        let layout = [
            "coalescible",
            "refused_by_a_vacant_realm",
            "contends_for_attention",
            "names_a_realm",
            "is_layout",
        ];
        let rows: Vec<(UseKind, Vec<&'static str>)> = vec![
            // A capture is reply-bearing (never coalesced), refused by a
            // vacant realm, and names no realm: observation is concurrent
            // by design and the high-rate path skips the realm-name clone.
            (UseKind::Capture, vec!["refused_by_a_vacant_realm"]),
            // A tree observation is a capture in a second form (P2.1.6):
            // the same verb, so the same row. Reply-bearing, refused by a
            // vacant realm (a realm with no live view has no tree to serve
            // that is not stale), and naming no realm, so the observe path
            // stays free of the realm-name clone for trees too.
            (
                UseKind::ObserveTree { since_version: 0 },
                vec!["refused_by_a_vacant_realm"],
            ),
            // Rows of that tree which the app has not drawn (P2.5.7): the
            // same verb, and the same row again.
            (rows_ask(1), vec!["refused_by_a_vacant_realm"]),
            (UseKind::Pointer(motion), actuation.to_vec()),
            (UseKind::Text(typed), actuation.to_vec()),
            // The node-addressed actuations (P2.3.2) are actuations: the
            // same verbs as the two rows above and the same row, because
            // what they add -- the compare-and-swap -- is a step of the
            // chain, not a different classification. Their `refused`
            // coalesces like any actuation's; `stale` never does, and that
            // is `voice_stale`'s, not a predicate's.
            (
                UseKind::ClickNode(NodeAct {
                    node: 1,
                    expected_epoch: 1,
                }),
                actuation.to_vec(),
            ),
            (
                UseKind::TypeInto(
                    NodeAct {
                        node: 1,
                        expected_epoch: 1,
                    },
                    "a".to_string(),
                ),
                actuation.to_vec(),
            ),
            // P2.3.9: a reveal is a pointer actuation like the click, and
            // contends for the human's attention for a reason of its own:
            // it moves what they are looking at.
            (
                UseKind::RevealNode(NodeAct {
                    node: 1,
                    expected_epoch: 1,
                }),
                actuation.to_vec(),
            ),
            // A launch: reply-bearing, NEVER refused by a vacant realm ("a
            // launch is never refused no_surface" -- that vacancy is the
            // state it exists to leave), contends for nothing, and names
            // the realm its template comes from.
            (UseKind::Launch, vec!["names_a_realm"]),
            (UseKind::LayoutFocus, layout.to_vec()),
            (
                UseKind::LayoutArrange(LayoutMode::Fullscreen),
                layout.to_vec(),
            ),
            (
                UseKind::LayoutArrange(LayoutMode::Windowed),
                layout.to_vec(),
            ),
            // A designation ask: reply-bearing (a coalesced-away terminal
            // leaves the client waiting forever for a resource it asked
            // for), exempt from every use-context question -- the
            // descriptor goes to the realm's shim, which exists from the
            // moment the realm does -- and, since issue #343, it NAMES A
            // REALM.
            //
            // That last one is the change, and it is not bookkeeping. A
            // designated descriptor is delivered *into* a realm, so the
            // obligation has to record which one and the redemption has to
            // re-ask whether that realm is still the same live realm. The
            // realm name is therefore resolved at admission, from the grant
            // row, exactly as a launch's template is -- and the cost is the
            // one realm-name clone this predicate exists to ration.
            //
            // `contends_for_attention` stays FALSE, and since P2.6.6 that is
            // the IDL's answer rather than a silence preserved: a designation
            // ask is never refused `preempted` or `consent_held`; a second
            // card is answered where the card is, by `busy` on the facet.
            (UseKind::Designate(AskedFor::Dir), vec!["names_a_realm"]),
            // An egress connection: reply-bearing, and exempt from every
            // use-context question -- it is not made to a window and the
            // human does not see it. It names a realm because an app's
            // connection is judged against the realm the app is in.
            (
                UseKind::Egress(EgressAsk {
                    endpoint: NetEndpoint {
                        host: "example.com".into(),
                        port: 443,
                    },
                    asker: EgressAsker::Principal,
                    looked_up: None,
                }),
                vec!["names_a_realm"],
            ),
        ];

        for (kind, want) in &rows {
            assert_eq!(
                &predicates_that_hold(kind),
                want,
                "{} classifies differently from its documented answer",
                use_kind_name(kind)
            );
        }

        // The census: every variant has a row. `use_kind_name`'s
        // wildcard-free match is what keeps this honest -- see
        // [`USE_KIND_NAMES`].
        let covered: BTreeSet<&str> = rows.iter().map(|(kind, _)| use_kind_name(kind)).collect();
        let all: BTreeSet<&str> = USE_KIND_NAMES.iter().copied().collect();
        assert_eq!(
            covered, all,
            "every UseKind variant needs a row above: the predicates decide \
             whether a vacant realm refuses it, whether its refusals coalesce \
             and whether the chokepoint resolves its realm, and a variant with \
             no row has had none of that asserted"
        );
    }

    // -- the token bucket ---------------------------------------------------

    #[test]
    fn bucket_bursts_to_capacity_then_holds_the_sustained_rate() {
        let t0 = Instant::now();
        let r = rate(5);
        let mut bucket = TokenBucket::full(r, t0);

        // The acceptance shape: at one instant a 5/s grant admits exactly
        // 5, and every refusal hints the same next-token time.
        for _ in 0..5 {
            assert_eq!(bucket.take(r, t0), Ok(()));
        }
        for _ in 0..95 {
            assert_eq!(bucket.take(r, t0), Err(200), "5/s => 200 ms per token");
        }

        // One interval later exactly one token accrued.
        let later = t0 + Duration::from_millis(200);
        assert_eq!(bucket.take(r, later), Ok(()));
        assert!(bucket.take(r, later).is_err());

        // Sub-interval progress is banked, never lost: 100 ms after the
        // last credit the hint is the 100 ms remainder.
        let mid = later + Duration::from_millis(100);
        assert_eq!(bucket.take(r, mid), Err(100));
    }

    #[test]
    fn bucket_never_exceeds_capacity_and_hint_is_never_zero() {
        let t0 = Instant::now();
        let r = rate(2);
        let mut bucket = TokenBucket::full(r, t0);
        assert_eq!(bucket.take(r, t0), Ok(()));
        assert_eq!(bucket.take(r, t0), Ok(()));

        // An hour idle refills to capacity, not beyond.
        let after_idle = t0 + Duration::from_secs(3600);
        assert_eq!(bucket.take(r, after_idle), Ok(()));
        assert_eq!(bucket.take(r, after_idle), Ok(()));
        let refused = bucket.take(r, after_idle);
        assert!(
            matches!(refused, Err(ms) if ms >= 1),
            "hint must be nonzero: {refused:?}"
        );
    }

    #[test]
    fn bucket_interval_rounds_up_so_the_ceiling_binds() {
        // 3/s: a truncated interval (333_333_333 ns) would admit slightly
        // more than 3/s over time; div_ceil keeps the admitted rate at or
        // below the ceiling.
        assert_eq!(interval_ns(rate(3)), 333_333_334);
        assert_eq!(interval_ns(rate(1)), 1_000_000_000);
        // Rates above 1e9/s still cost at least a nanosecond per event.
        assert_eq!(interval_ns(rate(u32::MAX)), 1);
    }

    // -- coordinate clamping ------------------------------------------------

    #[test]
    fn motion_clamps_into_the_live_view_and_passes_through_without_one() {
        let rgba = vec![0u8; 64 * 48 * 4];
        let view = RealmViewFrame {
            rgba: &rgba,
            width: 64,
            height: 48,
            surface: None,
            undescribed: Some(&[]),
        };
        let clamped = clamp_to_view(
            SeatInputKind::Motion { x: 1e6, y: -3.0 },
            live_view(Some(&view)),
        );
        assert_eq!(clamped, SeatInputKind::Motion { x: 63.0, y: 0.0 });

        let untouched = clamp_to_view(SeatInputKind::Motion { x: 1e6, y: -3.0 }, live_view(None));
        assert_eq!(untouched, SeatInputKind::Motion { x: 1e6, y: -3.0 });

        // Non-motion kinds are untouched.
        let scroll = SeatInputKind::Scroll {
            axis: vitrin_protocol::generated::vitrin_actuator_pointer::Axis::Vertical,
            value120: -120,
        };
        assert_eq!(clamp_to_view(scroll.clone(), Some(&view)), scroll);
    }

    /// **The clamp reads the frame it is handed, and nothing else**
    /// (WS-E.1.6, issue #212).
    ///
    /// Read what this does and does not establish, because the difference is
    /// where a vacuous test would sit. It pins that `clamp_to_view` is a
    /// function of its argument: hand it two different frames and it produces
    /// two different bounds. That is a real guard — it fails if someone later
    /// reaches for an output-sized or otherwise session-wide bound *inside*
    /// the clamp — and it is all a test at this level can reach.
    ///
    /// It does **not** establish #212's actual routing property, that the
    /// frame handed over is the *granted* realm's. That resolution happens in
    /// the caller ([`UseEnv::realm_view`], populated by realm id in
    /// `session`), so no argument this test constructs can exercise it: this
    /// test supplies the very binding the property is about, which is exactly
    /// the shape that made three earlier tests in this workstream vacuous.
    /// What pins the caller side is the mock-free gate
    /// `tests/integration/test_input_switch.py`, whose first and third cases
    /// drive a real agent's actuation into a realm the output is not showing
    /// and assert the flight recorder names that realm.
    ///
    /// **Per-realm view *sizes* do not exist today**, deliberately. There is
    /// one output and every realm's view composes at its size
    /// (`scene::realms`), so the two numbers agree in every running session;
    /// inventing a per-realm size would be window-management geometry, which
    /// PRD §5.1 keeps out of the core permanently. What is checkable — and is
    /// what a regression would break — is that the *source* is the realm's own
    /// frame rather than a session-wide one, which this test states by handing
    /// it two.
    #[test]
    fn the_clamp_bound_comes_from_the_frame_it_is_given_not_from_a_session_wide_one() {
        let small = vec![0u8; 8 * 6 * 4];
        let large = vec![0u8; 64 * 48 * 4];
        let realm_b = RealmViewFrame {
            rgba: &small,
            width: 8,
            height: 6,
            surface: None,
            undescribed: Some(&[]),
        };
        let realm_a = RealmViewFrame {
            rgba: &large,
            width: 64,
            height: 48,
            surface: None,
            undescribed: Some(&[]),
        };
        let far = || SeatInputKind::Motion { x: 1e6, y: 1e6 };
        assert_eq!(
            clamp_to_view(far(), live_view(Some(&realm_b))),
            SeatInputKind::Motion { x: 7.0, y: 5.0 },
            "a grant over realm B must clamp into B's own view"
        );
        assert_eq!(
            clamp_to_view(far(), live_view(Some(&realm_a))),
            SeatInputKind::Motion { x: 63.0, y: 47.0 },
            "...and one over realm A into A's, from the same function in the same build"
        );
    }

    // -- the one-path property (the reviewer's grep, run by CI) -------------

    fn rust_sources(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for entry in std::fs::read_dir(dir).expect("crate src dir is readable") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                rust_sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).expect("source file is readable");
                out.push((path, text));
            }
        }
    }

    /// The non-test portion of one source file: everything before the
    /// crate-conventional trailing unit-test module -- a `#[cfg(test)]`
    /// attribute immediately followed by a `mod tests` item (any
    /// visibility). The one-path property is about production code
    /// paths; test code legitimately decodes refusals and drives
    /// mechanics. A bare `#[cfg(test)]` on a single item (e.g. a
    /// test-only helper inside a production impl block) deliberately
    /// does NOT end the scan: production code after it stays scanned,
    /// and the gated item itself is scanned too -- erring closed, since
    /// a test-only helper that names an enforcement identifier deserves
    /// to trip the tripwire. (`#[cfg(any(test, ..))]` hooks like
    /// scripted consent likewise stay scanned.)
    fn non_test(text: &str) -> &str {
        let attr = format!("#[cfg({})]\n", "test");
        let mut from = 0;
        while let Some(found) = text[from..].find(&attr) {
            let at = from + found;
            let item = text[at + attr.len()..]
                .lines()
                .next()
                .unwrap_or("")
                .trim_start();
            let item = item
                .strip_prefix("pub(crate) ")
                .or_else(|| item.strip_prefix("pub "))
                .unwrap_or(item);
            if item.starts_with("mod tests") {
                return &text[..at];
            }
            from = at + attr.len();
        }
        text
    }

    /// Whether `c` can continue a Rust identifier -- the boundary test
    /// for [`count`]'s whole-identifier matching.
    fn is_ident(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_'
    }

    /// Count whole-identifier occurrences of `needle` in the non-test
    /// portion of `haystack`, per line, skipping comment lines. Matching
    /// the bare identifier -- never a call shape like `.name(` -- is
    /// what makes the tripwire evasion-resistant: every Rust
    /// construction that reaches a guarded item (method call, UFCS,
    /// `use` import plain or renamed, glob-imported bare name, fn
    /// pointer) must utter its identifier somewhere in the file; only a
    /// proc-macro could paste one invisibly, and this crate uses none.
    fn count(haystack: &str, needle: &str) -> usize {
        non_test(haystack)
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .map(|line| {
                let mut hits = 0;
                let mut from = 0;
                while let Some(found) = line[from..].find(needle) {
                    let at = from + found;
                    let end = at + needle.len();
                    let before = line[..at].chars().next_back().is_none_or(|c| !is_ident(c));
                    let after = line[end..].chars().next().is_none_or(|c| !is_ident(c));
                    if before && after {
                        hits += 1;
                    }
                    from = at + 1;
                }
                hits
            })
            .sum()
    }

    /// One tripwire of [`single_enforcement_path_is_grep_provable`]: an
    /// identifier that may appear only in its home module and (exactly
    /// `in_enforcement` times) in enforcement.rs.
    struct Rule<'r> {
        what: &'r str,
        needle: &'r str,
        /// Longer phrases whose occurrences are excused everywhere by
        /// subtraction: each contains the needle without naming the
        /// guarded item (the chokepoint's own outcome variant shares
        /// the wire event's `Refused` name, and so does an unrelated
        /// wire enum on another interface).
        ///
        /// **Every excusal must be a QUALIFIED path**, never a bare
        /// alias, which is what keeps the subtraction honest: a bare
        /// `Refused` anywhere outside the home module still trips the
        /// rule, so an excused enum can only spend its excusal by
        /// spelling out which enum it is.
        excused: &'r [&'r str],
        home: &'r str,
        /// Exact non-test occurrence count required in enforcement.rs.
        in_enforcement: usize,
    }

    #[test]
    fn single_enforcement_path_is_grep_provable() {
        // The acceptance criterion "exactly one code path to the check",
        // asserted against the crate's own sources. Needles are
        // assembled at runtime so this test's source never matches them
        // even if the truncation of its own test module ever regresses.
        let mut sources = Vec::new();
        rust_sources(
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
            &mut sources,
        );
        assert!(
            sources.iter().any(|(p, _)| p.ends_with("principal.rs")),
            "source scan must cover the crate"
        );

        // (1) The grant table's chokepoint query has exactly one caller
        // outside the table's own module: the chokepoint.
        let table_query = format!("check_use{}", "_grant");
        // (2) The principal-keyed admission query backs no path outside
        // the table module (it is the documented Phase-2 seam).
        // Whole-identifier matching keeps `check_use_grant` from
        // matching this shorter needle.
        let admission_query = format!("check_{}", "use");
        // (3) The `vitrin_grant.refused` event type is named at exactly
        // two non-test sites in the crate, both in this module: the
        // `UseOutcome::Refused` variant *declaration* and the single
        // emission-site construction in `voice_refusal`. Any second
        // construction -- canonical path, `use` import, rename, or glob
        // -- must utter the type name and trips the rule; *uses* of the
        // outcome variant are excused by subtraction so consumers (the
        // P1.4.5 flight recorder) can match on it anywhere.
        let refusal_name = format!("{}used", "Ref");
        let outcome_variant = format!("UseOutcome::{}used", "Ref");
        // ...and a THIRD name that is not this vocabulary at all: the wire's
        // `vitrin_shim_session.pointer_constraint_status` has a `refused`
        // entry (WS-E.4.2, issue #222), and an app being told its pointer lock
        // was declined has nothing to do with a principal's grant being
        // refused. It is excused by its own qualified path, exactly as the
        // chokepoint's outcome variant is, so a BARE `Refused` in
        // `input/constraint.rs` still trips this rule.
        let constraint_status = format!("PointerConstraintStatus::{}used", "Ref");
        // (4) The capture mechanics entry has exactly one caller outside
        // its home module: the chokepoint, after admission.
        let capture_entry = format!("render_{}", "frame");
        // (4b) The tree mechanics entry (P2.1.6), on the same terms as
        // the capture entry: exactly one caller outside its home module,
        // the chokepoint, after admission. Serving a tree is an observe-verb
        // use, and a second caller would be a tree leaving this process
        // that nothing judged.
        let tree_entry = format!("render_{}", "tree");
        // (4c) Rows an app handed over (P2.5.7) leave this process in one
        // event, built at one site: where the grant is judged a second time.
        let rows_event = format!("events::{}", "RowsReady");
        // (5) Emulated input is minted at exactly one site outside the
        // input module: the chokepoint, after admission.
        let emulated_ctor = format!("{}mulated", "e");
        // (6) The compare-and-swap (P2.3.3, C3): **exactly one
        // epoch-comparison site in the crate**. A node's epoch is read at one
        // non-test site outside its home module -- inside the comparison --
        // the comparison is defined once and called once, and the `stale`
        // event it answers with is built once. A second place that read a
        // node's epoch, or decided staleness, or voiced it, is the defect
        // P2.3.3 exists to prevent, and it trips here before review.
        let node_epoch_read = format!("node_{}", "epoch");
        // ... and so is the settle estimate a node in transition is refused
        // with (P2.3.4): a second reader would be a second place that
        // decided a node was not to be acted on.
        let settle_read = format!("settle_{}", "epoch");
        // ... and so is why a stale answer was stale (P2.3.7): it reads the
        // node's epoch to say so, and a second reader could decide on it.
        let cause_read = format!("stale_{}", "cause");
        let comparison = format!("compare_and_{}", "swap");
        let stale_event = format!("events::{}tale", "S");
        // (6b) **Exactly one comparison with an address pin** (P2.7.4, issue
        // #198): what a connection leads to against what its grant's row
        // holds. A second caller would be a second place that decided where a
        // grant goes.
        let pin_comparison = format!("connection_{}", "reach");

        // Each identifier is allowed in its home module (definition +
        // that module's own unit tests) and in enforcement.rs -- nowhere
        // else; and enforcement.rs contains an exact occurrence census,
        // so the chokepoint itself cannot quietly grow a second site.
        let rules = [
            Rule {
                what: "chokepoint table query",
                needle: &table_query,
                excused: &[],
                home: "grants.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "refusal event name",
                needle: &refusal_name,
                excused: &[&outcome_variant, &constraint_status],
                home: "enforcement.rs",
                in_enforcement: 2,
            },
            Rule {
                what: "capture mechanics entry",
                needle: &capture_entry,
                excused: &[],
                home: "capture.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "tree mechanics entry",
                needle: &tree_entry,
                excused: &[],
                home: "semantic/mod.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "handed-over rows event",
                needle: &rows_event,
                excused: &[],
                home: "enforcement.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "emulated-input mint",
                needle: &emulated_ctor,
                excused: &[],
                home: "input/mod.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "per-node epoch read",
                needle: &node_epoch_read,
                excused: &[],
                home: "semantic/epoch.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "settle-epoch read",
                needle: &settle_read,
                excused: &[],
                home: "semantic/epoch.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "stale-cause read",
                needle: &cause_read,
                excused: &[],
                home: "semantic/epoch.rs",
                in_enforcement: 1,
            },
            // Home is this module: the definition and its one call, and
            // nowhere else in the crate.
            Rule {
                what: "epoch comparison",
                needle: &comparison,
                excused: &[],
                home: "enforcement.rs",
                in_enforcement: 2,
            },
            Rule {
                what: "stale event construction",
                needle: &stale_event,
                excused: &[],
                home: "enforcement.rs",
                in_enforcement: 1,
            },
            Rule {
                what: "address-pin comparison",
                needle: &pin_comparison,
                excused: &[],
                home: "grants.rs",
                in_enforcement: 1,
            },
        ];
        for rule in &rules {
            let net = |text: &str| {
                count(text, rule.needle)
                    - rule
                        .excused
                        .iter()
                        .map(|excused| count(text, excused))
                        .sum::<usize>()
            };
            let mut in_enforcement = 0;
            for (path, text) in &sources {
                if path.ends_with("enforcement.rs") {
                    in_enforcement += net(text);
                } else {
                    assert!(
                        path.ends_with(rule.home) || net(text) == 0,
                        "{}: {} (`{}`) outside its home module and the \
                         chokepoint -- a second enforcement path",
                        path.display(),
                        rule.what,
                        rule.needle
                    );
                }
            }
            assert_eq!(
                in_enforcement, rule.in_enforcement,
                "exact {} census in the chokepoint",
                rule.what
            );
        }
        // The principal-keyed admission query backs no path outside the
        // table's own module (it is the documented Phase-2 seam).
        for (path, text) in &sources {
            assert!(
                path.ends_with("grants.rs") || count(text, &admission_query) == 0,
                "{}: the principal-keyed admission query must not back any path \
                 outside grants.rs",
                path.display()
            );
        }

        // (7) The human screenshot key's encoder (WS-E.2.4, issue #216),
        // censused in **both** directions so the one-path property's wording
        // above stays literally true.
        //
        // Forward: it is a sibling of `render_frame`, not a caller, so it must
        // have exactly one non-test caller outside `capture.rs` -- the drain in
        // `crate::screenshot` -- and zero occurrences here. A chokepoint that
        // grew a call to it would be an enforcement path producing a file
        // nobody judged; a second caller elsewhere would be a second way pixels
        // leave this process.
        //
        // Backward: `screenshot.rs` must not name the chokepoint's entry point.
        // "A human's screenshot never touches a grant" is the whole of issue
        // #216's title, and the honest way to keep a negative claim true is to
        // count the identifier rather than to re-read the file.
        let screenshot_encoder = format!("render_{}", "screenshot");
        let use_entry = format!("enforce_{}", "use");
        let mut encoder_callers = 0;
        for (path, text) in &sources {
            let hits = count(text, &screenshot_encoder);
            if path.ends_with("capture.rs") {
                continue;
            }
            assert!(
                !path.ends_with("enforcement.rs") || hits == 0,
                "the screenshot encoder must never be reachable from the enforcement \
                 chokepoint: a human holds no grant, and a picture is not a use"
            );
            encoder_callers += hits;
        }
        assert_eq!(
            encoder_callers, 1,
            "the screenshot encoder has exactly one non-test caller outside \
             capture.rs, and it is the human screenshot drain"
        );
        // **Positive controls first, because this half of the census errs OPEN.**
        // The loop below proves a negative over whichever files match a name,
        // so a rename makes it prove the negative over nothing and pass. Two
        // ways that happens and both are anticipated by the code it guards:
        // `screenshot.rs` growing into `screenshot/mod.rs` (its own docs plan
        // for a region and a window variant, and `Path::ends_with` matches
        // whole components, so the directory form would NOT match), and the
        // chokepoint's entry point being renamed out from under `use_entry`.
        // The forward half of this test already establishes the pattern 140
        // lines up; this half did not have it.
        let screenshot_sources: Vec<_> = sources
            .iter()
            .filter(|(path, _)| {
                path.ends_with("screenshot.rs")
                    || path.ends_with("screenshot/mod.rs")
                    || path
                        .parent()
                        .is_some_and(|parent| parent.ends_with("screenshot"))
            })
            .collect();
        assert!(
            !screenshot_sources.is_empty(),
            "the screenshot census matched no file: it proves a negative over whatever it \
             scans, so scanning nothing is a silent pass. Widen the match if the module was \
             renamed or split."
        );
        assert!(
            sources.iter().any(|(_, text)| count(text, &use_entry) > 0),
            "the `{use_entry}` needle matched nowhere in the crate, so asserting it is ABSENT \
             from the screenshot path proves nothing. The chokepoint's entry point was \
             probably renamed."
        );
        for (path, text) in &screenshot_sources {
            assert_eq!(
                count(text, &use_entry),
                0,
                "the human screenshot path must not name the enforcement entry \
                 point ({}): it holds no grant and has no principal to judge",
                path.display()
            );
            assert_eq!(
                count(text, &table_query),
                0,
                "the human screenshot path must not query the grant table ({})",
                path.display()
            );
        }

        // (6) The attention event's **delivery filter** (WS-E.1.7), excluded
        // from the enforcement path **by name rather than by accident**: it is
        // a query about who to *tell*, not about who may *act*, and the one
        // thing that would quietly turn it into a second authority site is a
        // call from inside the chokepoint. So the census is exact in both
        // directions -- zero here, exactly one non-test caller outside the
        // grant table, which is `session::open_attention_window`.
        let delivery_filter = format!("holds_{}", "verb");
        let mut filter_callers = 0;
        for (path, text) in &sources {
            let hits = count(text, &delivery_filter);
            if path.ends_with("grants.rs") {
                continue;
            }
            assert!(
                !path.ends_with("enforcement.rs") || hits == 0,
                "the attention delivery filter must never be called from the \
                 enforcement chokepoint: it says who to TELL, never who may ACT"
            );
            filter_callers += hits;
        }
        assert_eq!(
            filter_callers, 1,
            "the attention delivery filter has exactly one non-test caller \
             outside the grant table"
        );
    }

    // -- node-scoped grants (P2.2.6, issue #161): the adversarial suite ------

    use vitrin_protocol::generated::vitrin_actuator_pointer::ButtonState;
    use vitrin_protocol::generated::vitrin_view::{NodeProperty, NodeRole, NodeState};
    use vitrin_protocol::tree::{Bounds, Node as TreeNode, Tree};

    use crate::capture::REDACTED_XRGB8888;
    use crate::grants::{NodeSelector, ResourceRef};
    use crate::semantic::{EpochCause, PlacedSurface, ReadTree, TreeSlot};

    /// The fixture view is 64x48 and the realm's 48x32 surface sits at
    /// (8, 12) in it.
    const VIEW: (u32, u32) = (64, 48);
    const SURFACE: PlacedSurface = PlacedSurface {
        x: 8,
        y: 12,
        width: 48,
        height: 32,
    };

    /// A window holding a toolbar (with a button in it) and a field, in the
    /// surface's buffer coordinates, each with a source key so the core
    /// keeps its id across trees. `focus` names the one focused node by key;
    /// `toolbar: false` leaves the toolbar and its button out.
    fn app_tree(focus: Option<&str>, toolbar: bool) -> Tree {
        let node = |key: &str, (x, y, width, height), children: Vec<u32>| {
            let mut n = TreeNode {
                bounds: Some(Bounds {
                    x,
                    y,
                    width,
                    height,
                }),
                states: if focus == Some(key) {
                    vec![NodeState::Focused as u32]
                } else {
                    vec![]
                },
                children,
                ..TreeNode::default()
            };
            n.properties
                .insert(NodeProperty::SourceKey as u32, key.as_bytes().to_vec());
            n
        };
        let mut nodes = BTreeMap::new();
        nodes.insert(
            1,
            node(
                "window",
                (0, 0, 48, 32),
                if toolbar { vec![2, 4] } else { vec![4] },
            ),
        );
        if toolbar {
            nodes.insert(2, node("toolbar", (0, 0, 48, 8), vec![3]));
            nodes.insert(3, node("button", (2, 1, 10, 6), vec![]));
        }
        nodes.insert(4, node("field", (0, 16, 48, 10), vec![]));
        Tree { root: 1, nodes }
    }

    /// The core id the view's tree gives the node keyed `key`.
    fn core_id(slot: &TreeSlot, key: &str) -> u32 {
        let tree = slot.tree().expect("a tree is latched");
        *tree
            .nodes
            .iter()
            .find(|(_, n)| {
                n.properties
                    .get(&(NodeProperty::SourceKey as u32))
                    .map(Vec::as_slice)
                    == Some(key.as_bytes())
            })
            .expect("the key is in the tree")
            .0
    }

    /// One realm, one view, one principal holding one grant row whose
    /// resource the test chooses, and the chokepoint that judges its uses.
    struct NodeFixture {
        who: PrincipalIdentity,
        grants: crate::grants::GrantTable,
        row: GrantId,
        registry: PetitionRegistry,
        presence: crate::input::PhysicalPresenceMap,
        chokepoint: Chokepoint,
        slot: TreeSlot,
        rgba: Vec<u8>,
        /// What the tree does not describe of the view's pixels.
        undescribed: Option<Vec<crate::scene::DamageRect>>,
        /// The view object's record of what it was served.
        observer: semantic::ServedVersions,
    }

    /// What one use did: its outcome, every seat input handed to the
    /// delivery sink, and the bytes of the memfd it sent, if it sent one.
    struct Used {
        outcome: UseOutcome,
        delivered: Vec<SeatInputKind>,
        payload: Option<Vec<u8>>,
        /// Every frame the use sent, in order.
        sent: Vec<Vec<u8>>,
    }

    impl NodeFixture {
        /// The app's tree latched once, and a grant row over `resource`,
        /// which [`Self::toolbar`] names when the test wants the toolbar.
        fn new(focus: Option<&str>, resource: impl FnOnce(&TreeSlot) -> ResourceRef) -> Self {
            Self::with_verbs(
                focus,
                resource,
                Verb::OBSERVE | Verb::ACTUATE_POINTER | Verb::ACTUATE_TEXT,
            )
        }

        /// [`Self::new`], with the grant row holding exactly `verbs`.
        fn with_verbs(
            focus: Option<&str>,
            resource: impl FnOnce(&TreeSlot) -> ResourceRef,
            verbs: Verb,
        ) -> Self {
            let now = Instant::now();
            let who = PrincipalIdentity::parse("vitrin://local/principal/agent").unwrap();
            let mut slot = TreeSlot::default();
            slot.latch(ReadTree::read(app_tree(focus, true).encode().into_boxed_slice()).unwrap())
                .unwrap();
            let mut grants = crate::grants::GrantTable::new();
            let row = grants
                .insert(
                    crate::grants::GrantSpec {
                        principal_id: who.clone(),
                        realm_id: RealmId::new("realm-0"),
                        resource_ref: resource(&slot),
                        verbs,
                        expiry: None,
                        max_event_rate: rate(1000),
                        persistence: crate::grants::PersistenceRung::WhileRunning,
                        issuer: crate::grants::Issuer::HumanConsent,
                        pinned_addrs: None,
                    },
                    now,
                )
                .unwrap();
            // No source pixel is black, so a pixel not redacted cannot pass
            // for one that was.
            let rgba = (0..VIEW.1)
                .flat_map(|y| {
                    (0..VIEW.0).flat_map(move |x| [x as u8 | 0x80, y as u8 | 0x80, 0x55, 0xff])
                })
                .collect();
            Self {
                who,
                grants,
                row,
                registry: PetitionRegistry::new(
                    crate::petitions::ConsentPolicy::Interactive,
                    crate::petitions::PetitionConfig::default(),
                ),
                presence: crate::input::PhysicalPresenceMap::new(),
                chokepoint: Chokepoint::new(),
                slot,
                rgba,
                undescribed: Some(Vec::new()),
                observer: semantic::ServedVersions::default(),
            }
        }

        fn toolbar(slot: &TreeSlot) -> ResourceRef {
            let id = core_id(slot, "toolbar");
            ResourceRef::Node(slot.target(NodeSelector::parse(&format!("node:{id}")).unwrap()))
        }

        /// The app pushes a new tree, and the view latches it.
        fn push(&mut self, focus: Option<&str>, toolbar: bool) {
            self.push_tree(app_tree(focus, toolbar));
        }

        fn push_tree(&mut self, tree: Tree) {
            self.slot
                .latch(ReadTree::read(tree.encode().into_boxed_slice()).unwrap())
                .unwrap();
        }

        fn use_(&mut self, kind: UseKind) -> Used {
            let row = Some(self.row);
            self.use_as(kind, row)
        }

        /// One use through a handle whose row is `grant_row` (`None`: the
        /// handle never resolved `granted`).
        fn use_as(&mut self, kind: UseKind, grant_row: Option<GrantId>) -> Used {
            let realm = RealmId::new("realm-0");
            let view = RealmViewFrame {
                rgba: &self.rgba,
                width: VIEW.0,
                height: VIEW.1,
                surface: Some(SURFACE),
                undescribed: self.undescribed.as_deref(),
            };
            let mut delivered = Vec::new();
            let mut payload = None;
            let mut sent = Vec::new();
            let outcome = self
                .chokepoint
                .enforce_use(
                    UseRequest {
                        facet_id: 20,
                        grant_wire_id: 10,
                        grant_row,
                        principal: &self.who,
                        kind,
                    },
                    &mut self.grants,
                    &self.registry,
                    UseEnv {
                        own_designation_pending: false,
                        realm_view: Some(&view),
                        realm_tree: Some(&self.slot),
                        tree_observer: Some(&mut self.observer),
                        presence: &self.presence,
                        attention: &std::cell::RefCell::new(
                            crate::attention::AttentionSignal::detached(),
                        ),
                        physical_realm: None,
                        actuations: &mut |to: &RealmId, input: SeatInput| {
                            assert_eq!(to, &realm);
                            delivered.push(input.kind().clone());
                        },
                        grant_realm: Some(&realm),
                        layout: &mut |act| panic!("no layout act expected: {act:?}"),
                        launch: &mut |ask| panic!("no launch expected: {ask:?}"),
                        designate: &mut |_| panic!("no designation expected"),
                        connect: &mut |_, to, _| panic!("no connection expected: {to:?}"),
                    },
                    Instant::now(),
                    &mut |bytes, fd| {
                        sent.push(bytes.to_vec());
                        if let Some(fd) = fd {
                            let file = std::fs::File::from(fd.try_clone_to_owned().unwrap());
                            let mut bytes = Vec::new();
                            let mut offset = 0;
                            let mut chunk = [0u8; 4096];
                            loop {
                                let n =
                                    std::os::unix::fs::FileExt::read_at(&file, &mut chunk, offset)
                                        .unwrap();
                                if n == 0 {
                                    break;
                                }
                                bytes.extend_from_slice(&chunk[..n]);
                                offset += n as u64;
                            }
                            payload = Some(bytes);
                        }
                        Ok(())
                    },
                )
                .expect("transport is healthy");
            Used {
                outcome,
                delivered,
                payload,
                sent,
            }
        }
    }

    fn refused_not_granted(used: &Used) {
        assert!(
            matches!(
                used.outcome,
                UseOutcome::Refused {
                    code: Refusal::NotGranted,
                    ..
                }
            ),
            "expected not_granted, got {:?}",
            used.outcome
        );
        assert!(
            used.delivered.is_empty(),
            "a refused use delivers nothing: {:?}",
            used.delivered
        );
        assert!(used.payload.is_none(), "a refused use sends no memfd");
    }

    fn admitted(used: &Used) {
        assert!(
            matches!(used.outcome, UseOutcome::Admitted { .. }),
            "expected admission, got {:?}",
            used.outcome
        );
    }

    fn motion(x: f64, y: f64) -> UseKind {
        UseKind::Pointer(SeatInputKind::Motion { x, y })
    }

    fn press() -> UseKind {
        UseKind::Pointer(SeatInputKind::Button {
            button: 0x110,
            state: ButtonState::Pressed,
        })
    }

    fn type_(text: &str) -> UseKind {
        UseKind::Text(SeatInputKind::Text { text: text.into() })
    }

    /// Assert, pixel by pixel, that `frame` is the fixture's view with every
    /// pixel outside `kept` (view rectangles `(x, y, w, h)`) redacted.
    fn assert_redacted(fx: &NodeFixture, frame: &[u8], kept: &[(u32, u32, u32, u32)]) {
        let whole = crate::capture::tests::xrgb_of(&fx.rgba);
        assert_eq!(frame.len(), whole.len(), "the frame keeps its full size");
        for y in 0..VIEW.1 {
            for x in 0..VIEW.0 {
                let i = (y * VIEW.0 + x) as usize * 4;
                let inside = kept
                    .iter()
                    .any(|&(rx, ry, w, h)| x >= rx && x < rx + w && y >= ry && y < ry + h);
                let want = if inside {
                    &whole[i..i + 4]
                } else {
                    &REDACTED_XRGB8888[..]
                };
                assert_eq!(&frame[i..i + 4], want, "pixel ({x},{y}), inside: {inside}");
            }
        }
    }

    /// **Capture under a `node:` grant, per pixel**: the toolbar's rectangle
    /// placed in the view (8, 12, 48, 8; its button is inside it) is the
    /// source's, every other pixel is redacted; so is what was drawn since
    /// the tree described the surface, placed as the toolbar is; a frame the
    /// tree describes nothing of is redacted whole; and once the toolbar is
    /// gone, so is everything.
    #[test]
    fn a_node_grants_capture_is_redacted_outside_its_subtree_pixel_by_pixel() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let used = fx.use_(UseKind::Capture);
        admitted(&used);
        assert_redacted(&fx, used.payload.as_deref().unwrap(), &[(8, 12, 48, 8)]);

        // View x 20 to 30 over the toolbar's full height, and a spot off it.
        let drawn = |x, y, width, height| crate::scene::DamageRect {
            x: x - SURFACE.x as i32,
            y: y - SURFACE.y as i32,
            width,
            height,
        };
        fx.undescribed = Some(vec![drawn(20, 9, 10, 20), drawn(8, 30, 4, 4)]);
        let used = fx.use_(UseKind::Capture);
        admitted(&used);
        assert_redacted(
            &fx,
            used.payload.as_deref().unwrap(),
            &[(8, 12, 12, 8), (30, 12, 26, 8)],
        );

        fx.undescribed = None;
        let used = fx.use_(UseKind::Capture);
        admitted(&used);
        assert_redacted(&fx, used.payload.as_deref().unwrap(), &[]);

        fx.undescribed = Some(Vec::new());
        fx.push(None, false);
        let used = fx.use_(UseKind::Capture);
        admitted(&used);
        assert_redacted(&fx, used.payload.as_deref().unwrap(), &[]);
    }

    /// **A grant for one row's button is not one for the next row's.** The app
    /// draws row 4 into the objects of row 5, so the button keeps its id, its
    /// place and its name. The grant covers nothing while the row says "Row 4",
    /// at any epoch: not the button, not its pixels, not its record. It covers
    /// the button again once row 5 is back in it.
    #[test]
    fn a_node_grant_does_not_pass_to_the_next_row_drawn_into_its_button() {
        let _fd = crate::capture::tests::fd_lock();
        let row = |text: &str| {
            let mut tree = app_tree(Some("button"), true);
            let mut say = |id: u32, role: NodeRole, name: &str| {
                let node = tree.nodes.get_mut(&id).unwrap();
                node.role = role.to_wire();
                node.properties
                    .insert(NodeProperty::Name as u32, name.as_bytes().to_vec());
            };
            say(2, NodeRole::ListItem, text);
            say(3, NodeRole::Button, "Delete");
            tree
        };
        let mut fx = NodeFixture::new(None, |_| ResourceRef::WholeRealm);
        fx.push_tree(row("Row 5"));
        let button = core_id(&fx.slot, "button");
        let target = fx
            .slot
            .target(NodeSelector::parse(&format!("node:{button}")).unwrap());
        fx.row = fx
            .grants
            .insert(
                crate::grants::GrantSpec {
                    principal_id: fx.who.clone(),
                    realm_id: RealmId::new("realm-0"),
                    resource_ref: ResourceRef::Node(target),
                    verbs: Verb::OBSERVE | Verb::ACTUATE_POINTER | Verb::ACTUATE_TEXT,
                    expiry: None,
                    max_event_rate: rate(1000),
                    persistence: crate::grants::PersistenceRung::WhileRunning,
                    issuer: crate::grants::Issuer::HumanConsent,
                    pinned_addrs: None,
                },
                Instant::now(),
            )
            .unwrap();
        // The button is at (10, 13) in the view, 10 by 6.
        let click = |fx: &NodeFixture| {
            UseKind::ClickNode(NodeAct {
                node: button,
                expected_epoch: fx.slot.epoch(),
            })
        };
        let covers = |fx: &mut NodeFixture| {
            admitted(&fx.use_(motion(12.0, 14.0)));
            admitted(&fx.use_(press()));
            admitted(&fx.use_(type_("x")));
            admitted(&fx.use_(click(fx)));
            let used = fx.use_(UseKind::Capture);
            assert_redacted(fx, used.payload.as_deref().unwrap(), &[(10, 13, 10, 6)]);
            let used = fx.use_(UseKind::ObserveTree { since_version: 0 });
            let tree = Tree::decode(used.payload.as_deref().unwrap()).unwrap();
            assert_eq!(tree.root, button);
        };
        covers(&mut fx);

        fx.push_tree(row("Row 4"));
        assert_eq!(core_id(&fx.slot, "button"), button, "the same object");
        refused_not_granted(&fx.use_(press()));
        refused_not_granted(&fx.use_(motion(12.0, 14.0)));
        refused_not_granted(&fx.use_(type_("x")));
        let fresh = click(&fx);
        refused_not_granted(&fx.use_(fresh));
        let used = fx.use_(UseKind::Capture);
        assert_redacted(&fx, used.payload.as_deref().unwrap(), &[]);
        let used = fx.use_(UseKind::ObserveTree { since_version: 0 });
        assert_eq!(used.payload.as_deref().unwrap(), &semantic::EMPTY_TREE);

        fx.push_tree(row("Row 5"));
        covers(&mut fx);
    }

    /// A grant over a node the tree did not hold when it was asked for covers
    /// nothing once a node carries that id: nobody saw what they approved.
    #[test]
    fn a_node_grant_asked_for_before_its_node_was_there_covers_nothing() {
        let mut fx = NodeFixture::new(None, |slot| {
            let id = core_id(slot, "toolbar");
            let selector = NodeSelector::parse(&format!("node:{id}")).unwrap();
            ResourceRef::Node(TreeSlot::default().target(selector))
        });
        refused_not_granted(&fx.use_(motion(12.0, 14.0)));
    }

    /// One `request_rows` of the fixture's grant, admitted: what the runtime
    /// settles it with.
    fn asked_rows(fx: &mut NodeFixture, node: u32) -> AskedRows {
        let used = fx.use_(rows_ask(node));
        let UseOutcome::Asking {
            grant, node: scope, ..
        } = used.outcome
        else {
            panic!("expected admission, got {:?}", used.outcome)
        };
        assert!(used.sent.is_empty(), "its terminal waits on the app");
        AskedRows {
            id: RowsId(1),
            connection: crate::petitions::ConnectionId::from_u64_for_test(1),
            facet_id: 20,
            grant_wire_id: 10,
            grant,
            scope,
            cookie: 77,
            range: RowsRange {
                node,
                first: 5,
                count: 3,
            },
        }
    }

    fn handed(cost: u32) -> RowsEnd {
        RowsEnd::Ready(semantic::HandedRows {
            fd: crate::capture::sealed_frame_memfd(b"rows").unwrap(),
            size: 4,
            rows: 3,
            cost,
            digest: crate::recorder::ObservationDigest::of(b"rows"),
        })
    }

    const STANDS: ConnectionStanding = ConnectionStanding::Stands { until: None };

    /// **Rows an app has not drawn are judged at both ends** (P2.5.7): the use
    /// is admitted like any other of its verb and delivers nothing, and what
    /// the app hands over is delivered only while the grant still stands and
    /// still reaches the list.
    #[test]
    fn rows_are_delivered_only_while_the_grant_stands_and_reaches_the_list() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let toolbar = core_id(&fx.slot, "toolbar");
        let asked = asked_rows(&mut fx, toolbar);
        let settle = |fx: &mut NodeFixture, end, standing| {
            let (point, slot) = (&mut fx.chokepoint, Some(&fx.slot));
            point.settle_rows(&asked, end, standing, slot, Instant::now())
        };

        let settled = settle(&mut fx, handed(7), STANDS);
        assert_eq!(settled.outcome, "ready");
        let (to, ready) = view::events::RowsReady::decode(&settled.frame, settled.fd).unwrap();
        assert_eq!((to, ready.cookie, ready.size), (20, 77, 4));
        assert_eq!(ready.version, fx.slot.epoch());
        let (rows, tree) = settled.delivered.unwrap();
        assert_eq!((rows, tree.bytes, tree.version), (3, 4, ready.version));

        for (standing, code) in [
            (ConnectionStanding::Revoked, Refusal::Revoked),
            (ConnectionStanding::Expired, Refusal::Expired),
        ] {
            let settled = settle(&mut fx, handed(7), standing);
            assert!(settled.delivered.is_none());
            let (to, refused) =
                grant::events::Refused::decode(&settled.frame, settled.fd).expect("a refusal");
            assert_eq!((to, refused.verb, refused.code), (10, Verb::OBSERVE, code));
        }

        let gone = |settled: SettledRows| {
            assert!(settled.delivered.is_none());
            let (_, end) =
                view::events::RowsUnavailable::decode(&settled.frame, settled.fd).unwrap();
            assert_eq!((end.cookie, end.reason), (77, RowsFailure::Gone));
        };
        fx.push(None, false);
        gone(settle(&mut fx, handed(7), STANDS));
        gone(settle(
            &mut fx,
            RowsEnd::Unavailable(RowsFailure::NotOffered),
            STANDS,
        ));
        let none = fx
            .chokepoint
            .settle_rows(&asked, handed(7), STANDS, None, Instant::now());
        gone(none);
    }

    /// Under a `node:` grant another list is refused, whether or not there is
    /// one, and nobody without `observe` asks for rows at all.
    #[test]
    fn rows_outside_the_grant_are_refused_and_nothing_is_asked() {
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let field = core_id(&fx.slot, "field");
        for node in [field, 4_000] {
            refused_not_granted(&fx.use_(rows_ask(node)));
        }
        let mut fx =
            NodeFixture::with_verbs(None, |_| ResourceRef::WholeRealm, Verb::ACTUATE_POINTER);
        let field = core_id(&fx.slot, "field");
        refused_not_granted(&fx.use_(rows_ask(field)));
    }

    /// What reading an app's rows cost is the asking grant's to pay, from the
    /// budget its trees are paid from.
    #[test]
    fn a_grant_pays_for_the_rows_it_was_handed() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, |_| ResourceRef::WholeRealm);
        let field = core_id(&fx.slot, "field");
        let asked = asked_rows(&mut fx, field);
        let cost = vitrin_protocol::tree::MAX_NODES as u32;
        for _ in 0..2 {
            let slot = Some(&fx.slot);
            fx.chokepoint
                .settle_rows(&asked, handed(cost), STANDS, slot, Instant::now());
        }
        for kind in [rows_ask(field), UseKind::ObserveTree { since_version: 0 }] {
            let used = fx.use_(kind);
            assert!(
                matches!(
                    used.outcome,
                    UseOutcome::Refused {
                        code: Refusal::RateLimited,
                        ..
                    }
                ),
                "{:?}",
                used.outcome
            );
        }
    }

    /// The same view under a whole-realm grant is not redacted at all: the
    /// scope is the `node:` row's, and nothing else changed.
    #[test]
    fn a_whole_realm_grants_capture_is_the_whole_view() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, |_| ResourceRef::WholeRealm);
        let used = fx.use_(UseKind::Capture);
        admitted(&used);
        assert_redacted(
            &fx,
            used.payload.as_deref().unwrap(),
            &[(0, 0, VIEW.0, VIEW.1)],
        );
        admitted(&fx.use_(motion(20.0, 30.0)));
    }

    /// **The pointer, adversarially**: a press before any move, a move onto
    /// the field beside the toolbar, a move far outside the view, and every
    /// use once the toolbar is gone are refused `not_granted` and deliver
    /// nothing; a move onto the toolbar is delivered, and a press lands at
    /// that move, re-asserted, even after a refused move elsewhere.
    #[test]
    fn an_actuation_outside_the_subtree_is_refused_and_delivers_nothing() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);

        refused_not_granted(&fx.use_(press()));
        refused_not_granted(&fx.use_(motion(20.0, 30.0)));
        refused_not_granted(&fx.use_(motion(-1000.0, -1000.0)));
        refused_not_granted(&fx.use_(motion(7.9, 15.0)));

        let used = fx.use_(motion(20.0, 15.0));
        admitted(&used);
        assert_eq!(used.delivered, [SeatInputKind::Motion { x: 20.0, y: 15.0 }]);

        refused_not_granted(&fx.use_(motion(20.0, 30.0)));
        let used = fx.use_(press());
        admitted(&used);
        assert_eq!(
            used.delivered,
            [
                SeatInputKind::Motion { x: 20.0, y: 15.0 },
                SeatInputKind::Button {
                    button: 0x110,
                    state: ButtonState::Pressed
                },
            ],
            "the press lands where this grant last moved, put back first"
        );

        // The toolbar is gone from the app's tree: its id is never reissued,
        // so nothing is in scope any more, at the old point or anywhere.
        fx.push(None, false);
        refused_not_granted(&fx.use_(press()));
        refused_not_granted(&fx.use_(motion(20.0, 15.0)));
        refused_not_granted(&fx.use_(motion(20.0, 30.0)));
    }

    /// **Re-identification drift at the authority boundary** (plan R2.5): a
    /// granted node the core can still tell is the same element takes the
    /// grant with it when it moves; one it can no longer tell apart from a
    /// twin is invalidated, and the grant reaches neither twin, nor anything
    /// else, from then on. A wrong guess here would be authority redirection.
    #[test]
    fn a_grant_follows_its_element_and_ends_when_the_core_cannot_tell_it_apart() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let toolbar = core_id(&fx.slot, "toolbar");

        // The app moves the toolbar 24 rows down, under the field (and
        // renumbers everything): same key, same role, so the same core id,
        // and the grant moves with it.
        let mut moved = app_tree(None, true);
        moved.nodes.get_mut(&2).unwrap().bounds = Some(Bounds {
            x: 0,
            y: 24,
            width: 48,
            height: 8,
        });
        moved.nodes.get_mut(&4).unwrap().bounds = Some(Bounds {
            x: 0,
            y: 0,
            width: 48,
            height: 10,
        });
        let renumbered = Tree {
            root: 7,
            nodes: moved
                .nodes
                .into_iter()
                .map(|(id, mut n)| {
                    n.children = n.children.iter().map(|c| c + 6).collect();
                    (id + 6, n)
                })
                .collect(),
        };
        fx.push_tree(renumbered);
        assert_eq!(
            core_id(&fx.slot, "toolbar"),
            toolbar,
            "the core kept the element's id"
        );
        refused_not_granted(&fx.use_(motion(40.0, 15.0)));
        admitted(&fx.use_(motion(40.0, 39.0)));
        let used = fx.use_(UseKind::Capture);
        // The toolbar at buffer (0, 24, 48, 8); its button keeps its old
        // bounds (2, 1, 10, 6), and it is the toolbar's child, so kept too.
        assert_redacted(
            &fx,
            used.payload.as_deref().unwrap(),
            &[(8, 36, 48, 8), (10, 13, 10, 6)],
        );

        // Now the app drops its keys and draws two identical toolbars where
        // there was one: the core cannot tell which is the granted element,
        // so it names neither with the granted id.
        let keyless = |n: &TreeNode| {
            let mut n = n.clone();
            n.properties.clear();
            n
        };
        let original = app_tree(None, true);
        let twin_tree = Tree {
            root: 1,
            nodes: BTreeMap::from([
                (
                    1,
                    TreeNode {
                        children: vec![2, 5, 4],
                        ..keyless(&original.nodes[&1])
                    },
                ),
                (2, keyless(&original.nodes[&2])),
                (3, keyless(&original.nodes[&3])),
                (
                    5,
                    TreeNode {
                        children: vec![6],
                        ..keyless(&original.nodes[&2])
                    },
                ),
                (6, keyless(&original.nodes[&3])),
                (4, keyless(&original.nodes[&4])),
            ]),
        };
        fx.push_tree(twin_tree);
        let tree = fx.slot.tree().unwrap();
        assert!(
            !tree.nodes.contains_key(&toolbar),
            "the ambiguous element lost the granted id"
        );
        refused_not_granted(&fx.use_(motion(20.0, 15.0)));
        refused_not_granted(&fx.use_(press()));
        let used = fx.use_(UseKind::Capture);
        assert_redacted(&fx, used.payload.as_deref().unwrap(), &[]);
        let used = fx.use_(UseKind::ObserveTree { since_version: 0 });
        assert_eq!(
            Tree::decode(used.payload.as_deref().unwrap()).unwrap(),
            Tree::empty()
        );
    }

    /// **Text, adversarially**: typed only while the tree's one focused node
    /// is in the subtree. Focus on the field beside it, on the window above
    /// it, or nowhere refuses `not_granted` and delivers nothing.
    #[test]
    fn text_is_delivered_only_while_focus_is_inside_the_subtree() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(Some("field"), NodeFixture::toolbar);
        refused_not_granted(&fx.use_(type_("secret")));
        fx.push(Some("window"), true);
        refused_not_granted(&fx.use_(type_("secret")));
        fx.push(None, true);
        refused_not_granted(&fx.use_(type_("secret")));

        fx.push(Some("button"), true);
        let used = fx.use_(type_("ok"));
        admitted(&used);
        assert_eq!(used.delivered, [SeatInputKind::Text { text: "ok".into() }]);
    }

    /// **One text may not carry itself out of the subtree**
    /// (GHSA-5w2m-3xjh-843c). Focus is judged once for the whole string, and
    /// a tab in it, or a newline with text behind it, is a key that can move
    /// focus before the rest arrives. Both requests refuse such a text
    /// `not_granted` with the focus where it should be, and deliver none of
    /// it. A newline that ends the text is delivered, and a whole-realm
    /// grant's text is not affected.
    #[test]
    fn a_node_grants_text_may_not_move_focus_and_go_on() {
        let _fd = crate::capture::tests::fd_lock();
        let into = |node, epoch, text: &str| {
            UseKind::TypeInto(
                NodeAct {
                    node,
                    expected_epoch: epoch,
                },
                text.into(),
            )
        };
        let mut fx = NodeFixture::new(Some("button"), NodeFixture::toolbar);
        let (button, epoch) = (core_id(&fx.slot, "button"), fx.slot.epoch());
        for text in [
            "x\ty", "\ty", "x\t", "\t", "x\ny", "\n\n", "x\n\t", "x\ty\n",
        ] {
            refused_not_granted(&fx.use_(type_(text)));
            refused_not_granted(&fx.use_(into(button, epoch, text)));
        }
        for text in ["x", "x\n", "\n", ""] {
            for kind in [type_(text), into(button, epoch, text)] {
                let used = fx.use_(kind);
                admitted(&used);
                assert_eq!(used.delivered, [SeatInputKind::Text { text: text.into() }]);
            }
        }

        let mut fx = NodeFixture::new(Some("button"), whole_realm);
        let text = "a\tb\nc";
        for kind in [type_(text), into(button, epoch, text)] {
            let used = fx.use_(kind);
            admitted(&used);
            assert_eq!(used.delivered, [SeatInputKind::Text { text: text.into() }]);
        }
    }

    /// **An observe pays for the trees it has compared**, beside its token: a
    /// grant that has had too much worked out is refused `rate_limited`, with
    /// the time to wait, until that is paid for. Nothing else it does waits.
    #[test]
    fn an_observe_pays_for_the_trees_it_has_compared() {
        use std::os::fd::OwnedFd;
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(None, whole_realm);
        let first = fx.slot.epoch();
        let observe = || UseKind::ObserveTree {
            since_version: first,
        };
        admitted(&fx.use_(UseKind::ObserveTree { since_version: 0 }));
        let owed = |fx: &NodeFixture| fx.chokepoint.states[&10].walks.owed(Instant::now());
        assert_eq!(owed(&fx), Duration::ZERO, "a full tree is only copied");
        fx.push(Some("field"), true);
        admitted(&fx.use_(observe()));
        let walks = &mut fx.chokepoint.states.get_mut(&10).unwrap().walks;
        assert_ne!(*walks, semantic::WalkBudget::default(), "it was charged");

        let minute = 60 * semantic::WALKED_PER_SECOND as usize;
        walks.charge(minute, Instant::now());
        let used = fx.use_(observe());
        assert!(matches!(
            used.outcome,
            UseOutcome::Refused {
                code: Refusal::RateLimited,
                ..
            }
        ));
        let (_, refused) = grant::events::Refused::decode(&used.sent[0], None::<OwnedFd>).unwrap();
        assert!((50_000..60_000).contains(&refused.retry_after_ms));
        admitted(&fx.use_(UseKind::Capture));
    }

    /// **The tree, under a `node:` grant**: the subtree rooted at the
    /// toolbar, and nothing else, and the empty tree once it is gone.
    #[test]
    fn a_node_grants_tree_is_its_subtree() {
        let _fd = crate::capture::tests::fd_lock();
        let mut fx = NodeFixture::new(Some("field"), NodeFixture::toolbar);
        let (toolbar, button) = (core_id(&fx.slot, "toolbar"), core_id(&fx.slot, "button"));
        let used = fx.use_(UseKind::ObserveTree { since_version: 0 });
        admitted(&used);
        let tree = Tree::decode(used.payload.as_deref().unwrap()).unwrap();
        assert_eq!(tree.root, toolbar);
        assert_eq!(
            tree.nodes.keys().copied().collect::<BTreeSet<_>>(),
            BTreeSet::from([toolbar, button])
        );

        fx.push(Some("field"), false);
        let used = fx.use_(UseKind::ObserveTree { since_version: 0 });
        admitted(&used);
        assert_eq!(
            Tree::decode(used.payload.as_deref().unwrap()).unwrap(),
            Tree::empty()
        );
    }

    #[test]
    fn single_path_scan_catches_the_documented_evasion_shapes() {
        // The tripwire's own regression tests: the constructions a
        // call-shaped pattern (`.name(`, `events::Name {`) would miss
        // must all count as occurrences, and the truncation must stop
        // only at the trailing tests module, not at a mid-file
        // `#[cfg(test)]` item.
        let needle = format!("check_use{}", "_grant");
        // Method call, UFCS, fn-pointer take, plain import, renamed
        // import: one occurrence each.
        for line in [
            "let v = table.check_use_grant(row, p, verb, now);",
            "let v = GrantTable::check_use_grant(&table, row, p, verb, now);",
            "let f = GrantTable::check_use_grant;",
            "use crate::grants::GrantTable::check_use_grant;",
            "use crate::grants::check_use_grant as q;",
        ] {
            assert_eq!(count(line, &needle), 1, "must catch: {line}");
        }
        // Whole-identifier discipline: a longer identifier is not the
        // guarded one, and comment lines stay prose.
        assert_eq!(count("fn check_use_granted() {}", &needle), 0);
        assert_eq!(count("// mentions check_use_grant only", &needle), 0);
        let shorter = format!("check_{}", "use");
        assert_eq!(
            count("table.check_use_grant(row, p, verb, now);", &shorter),
            0,
            "`check_use_grant` must not match the `check_use` needle"
        );
        assert_eq!(count("table.check_use(p, realm, verb, now);", &shorter), 1);

        // Truncation: a bare #[cfg(test)] item mid-file does not end the
        // scan (production code after it stays visible); the trailing
        // tests module does, with or without a visibility prefix.
        let attr = format!("#[cfg({})]", "test");
        let mid_file = format!(
            "impl S {{\n{attr}\n    fn helper() {{}}\n    fn prod(t: &T) {{ t.check_use_grant(); }}\n}}\n"
        );
        assert_eq!(
            count(&mid_file, &needle),
            1,
            "mid-file cfg(test) must not blind the scan"
        );
        for module in ["mod tests {", "pub(crate) mod tests {"] {
            let tail = format!("fn prod() {{}}\n{attr}\n{module}\n    fn t(x: &X) {{ x.check_use_grant(); }}\n}}\n");
            assert_eq!(
                count(&tail, &needle),
                0,
                "the trailing tests module is excluded"
            );
        }
    }

    // -- the deferred terminal (issue #343) --------------------------------

    /// A grant row carrying `designate_file`.
    ///
    /// **No longer a widening.** `designate_file` is inside
    /// `SERVED_VERB_BITS` since P2.6.6 (issue #190), so a petition can mint
    /// exactly this row and the arm below is on a live path -- which is what
    /// `a_designation_is_served_and_a_pickerless_deployment_still_refuses_loudly`
    /// now asserts, in place of the unreachability claim that stood here.
    /// Building the row by hand is still what these tests want, for the
    /// ordinary reason: they are about the chokepoint's arm, not about
    /// petition admission.
    fn designation_row(
        table: &mut crate::grants::GrantTable,
        who: &PrincipalIdentity,
        rung: crate::grants::PersistenceRung,
        at: Instant,
    ) -> GrantId {
        table
            .insert(
                crate::grants::GrantSpec {
                    principal_id: who.clone(),
                    realm_id: RealmId::new("realm-0"),
                    resource_ref: crate::grants::ResourceRef::WholeRealm,
                    verbs: Verb::DESIGNATE_FILE,
                    expiry: None,
                    max_event_rate: std::num::NonZeroU32::new(20).unwrap(),
                    persistence: rung,
                    issuer: crate::grants::Issuer::HumanConsent,
                    pinned_addrs: None,
                },
                at,
            )
            .expect("a valid row")
    }

    /// What the designation sink was handed, recorded for assertion.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct SinkSaw {
        realm: RealmId,
        grant: GrantId,
        ask: AskedFor,
        spent_once: bool,
        facet_id: u32,
        grant_wire_id: u32,
    }

    /// Drive one designation ask through the real chokepoint against a sink
    /// the caller supplies, and hand back the outcome plus what the sink saw.
    fn designate_once(
        rung: crate::grants::PersistenceRung,
        ask: AskedFor,
        answer: Result<DesignationId, DesignateRefusal>,
    ) -> (UseOutcome, Option<SinkSaw>) {
        let now = Instant::now();
        let who = PrincipalIdentity::parse("vitrin://local/principal/agent")
            .expect("fixture identity parses");
        let mut grants = crate::grants::GrantTable::new();
        let row = designation_row(&mut grants, &who, rung, now);
        let registry = PetitionRegistry::new(
            crate::petitions::ConsentPolicy::Interactive,
            crate::petitions::PetitionConfig::default(),
        );
        let presence = crate::input::PhysicalPresenceMap::new();
        let realm = RealmId::new("realm-0");
        let mut seen = None;
        let mut chokepoint = Chokepoint::new();
        let outcome = chokepoint
            .enforce_use(
                UseRequest {
                    facet_id: 20,
                    grant_wire_id: 10,
                    grant_row: Some(row),
                    principal: &who,
                    kind: UseKind::Designate(ask),
                },
                &mut grants,
                &registry,
                UseEnv {
                    own_designation_pending: false,
                    // No view: a designation is not refused by a vacant realm
                    // (`refused_by_a_vacant_realm` is false for it), and a
                    // test that supplied one could not tell the difference.
                    realm_view: None,
                    realm_tree: None,
                    tree_observer: None,
                    presence: &presence,
                    attention: &std::cell::RefCell::new(
                        crate::attention::AttentionSignal::detached(),
                    ),
                    physical_realm: None,
                    actuations: &mut |_realm, _input| panic!("no actuation expected"),
                    grant_realm: Some(&realm),
                    layout: &mut |act| panic!("no layout act expected: {act:?}"),
                    launch: &mut |ask| panic!("no launch expected: {ask:?}"),
                    designate: &mut |ask: DesignateAsk<'_>| {
                        seen = Some(SinkSaw {
                            realm: ask.realm.clone(),
                            grant: ask.grant,
                            ask: ask.ask,
                            spent_once: ask.spent_once,
                            facet_id: ask.facet_id,
                            grant_wire_id: ask.grant_wire_id,
                        });
                        answer
                    },
                    connect: &mut |_, to, _| panic!("no connection expected: {to:?}"),
                },
                now,
                &mut |_frame, _fd| Ok(()),
            )
            .expect("transport is healthy");
        (outcome, seen)
    }

    /// **The verb is served, and a deployment with no picker behind it still
    /// refuses loudly** — the two halves of the same rule, asserted together
    /// because either alone is misleading.
    ///
    /// This test replaces `a_designation_is_unreachable_in_the_shipped_build`,
    /// which asserted that `designate_file` was **outside**
    /// `SERVED_VERB_BITS` so that serving it could never happen silently.
    /// **This is the change it was written for** (P2.6.6, issue #190): the
    /// core-drawn picker exists, the bit moved in, and the guard's job now
    /// inverts. It stops being "nothing serves this" and becomes "serving it
    /// is not on its own enough" — because a verb served with no mechanism
    /// behind it is the condition the IDL forbids, and the *bit* is not the
    /// mechanism. [`UseEnv::designate`] is; a deployment that could not open
    /// its picker root installs a sink that refuses
    /// [`DesignateRefusal::Unavailable`], and that must reach the client as
    /// `internal` rather than as anything a human could be blamed for.
    ///
    /// The tests below therefore run against a live path now, not an
    /// unreachable one, and each is a statement about a deployment as well as
    /// about a mechanism.
    #[test]
    fn a_designation_is_served_and_a_pickerless_deployment_still_refuses_loudly() {
        assert_ne!(
            Verb::DESIGNATE_FILE.bits() & crate::grants::SERVED_VERB_BITS,
            0,
            "`designate_file` left SERVED_VERB_BITS: no petition can mint a row carrying it, \
             so step 4 refuses every designation `not_granted` and the picker is unreachable \
             however well it works"
        );
        // ...and the bit alone admits nothing. A deployment with no picker
        // answers `internal` -- the code that says the core is broken -- never
        // a policy-shaped refusal that would read as the human having decided
        // something.
        let (outcome, seen) = designate_once(
            crate::grants::PersistenceRung::WhileRunning,
            AskedFor::Dir,
            Err(DesignateRefusal::Unavailable),
        );
        assert!(
            matches!(
                outcome,
                UseOutcome::Refused {
                    code: Refusal::Internal,
                    voiced: true,
                    ..
                }
            ),
            "a served verb with no mechanism behind it must answer internal and voice it, \
             got {outcome:?}"
        );
        assert!(seen.is_some(), "the sink is consulted before the refusal");
    }

    /// **A terminal the sink produced itself silences the chokepoint.**
    ///
    /// The ledger's `busy` and `full` are answered on the powerbox facet by
    /// whatever owns cards, so exactly one terminal reaches the client. A
    /// chokepoint that voiced a `vitrin_grant.refused` beside it would be the
    /// second, and the client would pair them positionally against one ask.
    #[test]
    fn a_facet_answered_designation_voices_nothing_at_the_chokepoint() {
        let (outcome, seen) = designate_once(
            crate::grants::PersistenceRung::Once,
            AskedFor::File { write: false },
            Err(DesignateRefusal::Answered),
        );
        let UseOutcome::Admitted {
            frame, spent_once, ..
        } = outcome
        else {
            panic!(
                "a sink that answered on the facet must leave the chokepoint silent, got \
                 {outcome:?}"
            );
        };
        assert!(frame.is_none(), "a designation delivers no observation");
        assert!(
            spent_once,
            "the admission still spent the rung, and the journal still owes a grant_spent line"
        );
        assert!(seen.is_some(), "the sink was consulted");
    }

    /// **An admitted ask whose card goes up is `Owed`, not `Admitted`.**
    ///
    /// The whole point of the variant: the chain said yes and the rung is
    /// spent, and nothing has been delivered. A journal line saying `allowed`
    /// here would name a descriptor no client has received.
    #[test]
    fn an_admitted_designation_owes_its_terminal_rather_than_producing_one() {
        let (outcome, seen) = designate_once(
            crate::grants::PersistenceRung::WhileRunning,
            AskedFor::File { write: true },
            Ok(DesignationId::from_u32_for_test(7)),
        );
        let UseOutcome::Owed {
            designation,
            expires_in_ms,
            spent_once,
            ..
        } = outcome
        else {
            panic!("an admitted designation must owe its terminal, got {outcome:?}");
        };
        assert_eq!(designation.get(), 7, "the ledger's name, not the core's");
        assert_eq!(
            expires_in_ms,
            PICKER_DEADLINE.as_millis() as u32,
            "the client is told how long it has, and it is the deadline this build uses"
        );
        assert!(!spent_once, "a while_running rung is not spent by one use");
        let saw = seen.expect("the sink was consulted");
        assert_eq!(
            saw.realm.as_str(),
            "realm-0",
            "the realm comes from the grant row"
        );
        assert_eq!(
            saw.ask,
            AskedFor::File { write: true },
            "request_file's mode must reach the picker, or it cannot open as asked"
        );
        assert!(!saw.spent_once);
        assert_eq!((saw.facet_id, saw.grant_wire_id), (20, 10));
    }

    /// **A `once` rung is spent at admission, and the sink is told.**
    ///
    /// This is the fact a redemption cannot work without: `commit_use` marks
    /// the row `Spent` before the operation, and `refusal_for` reports
    /// `Spent` as `Expired` — so a redemption that re-asked the table naively
    /// would refuse every single-use designation. The ticket carries
    /// `spent_once` precisely so the forgiveness can be narrow, and this is
    /// where the chokepoint hands that fact over.
    #[test]
    fn a_once_rung_is_spent_at_admission_and_the_sink_is_told() {
        let (outcome, seen) = designate_once(
            crate::grants::PersistenceRung::Once,
            AskedFor::Dir,
            Ok(DesignationId::from_u32_for_test(1)),
        );
        let UseOutcome::Owed { spent_once, .. } = outcome else {
            panic!("expected an owed terminal, got {outcome:?}");
        };
        assert!(
            spent_once,
            "a once rung is spent by the ask, so the journal owes a grant_spent line"
        );
        let saw = seen.expect("the sink was consulted");
        assert_eq!(saw.ask, AskedFor::Dir, "request_dir carries no mode");
        assert!(
            saw.spent_once,
            "the sink must be told the rung was spent, or the redemption cannot tell \\
             \"this row is Spent because of me\" from \"this row died\""
        );
    }

    /// **An owed admission reports its admission facts**, so the journal
    /// still records a spent rung and a claimed attention window.
    ///
    /// The accessor exists because matching `UseOutcome::Admitted` at those
    /// two sites is how the deferred arm would have silently stopped
    /// journaling either one.
    #[test]
    fn an_owed_outcome_reports_the_same_admission_facts_a_synchronous_one_does() {
        let grant = GrantId::from_u64_for_test(3);
        let owed = UseOutcome::Owed {
            grant,
            designation: DesignationId::from_u32_for_test(1),
            expires_in_ms: 1000,
            spent_once: true,
            attention_claimed: true,
        };
        let admission = owed.admission().expect("an owed use admitted something");
        assert_eq!(admission.grant, grant);
        assert!(admission.spent_once);
        assert!(admission.attention_claimed);
        assert!(
            UseOutcome::Refused {
                code: Refusal::Internal,
                voiced: true,
                reach: None,
            }
            .admission()
            .is_none(),
            "a refusal admitted nothing"
        );
    }

    // -- the compare-and-swap (P2.3.2) ----------------------------------------

    fn click(node: u32, expected_epoch: u32) -> UseKind {
        UseKind::ClickNode(NodeAct {
            node,
            expected_epoch,
        })
    }

    fn type_into(node: u32, expected_epoch: u32) -> UseKind {
        UseKind::TypeInto(
            NodeAct {
                node,
                expected_epoch,
            },
            "hi".into(),
        )
    }

    fn whole_realm(_: &TreeSlot) -> ResourceRef {
        ResourceRef::WholeRealm
    }

    /// The use was answered `stale` at `current_epoch`, on the wire exactly
    /// once, and nothing of it was delivered; its target is not in
    /// transition, so `retry_after_epoch` is 0.
    fn stale_at(used: &Used, node: u32, current_epoch: u32) {
        stale_retry(used, node, current_epoch, 0);
    }

    /// [`stale_at`], naming `retry_after_epoch` (P2.3.4).
    fn stale_retry(used: &Used, node: u32, current_epoch: u32, retry_after_epoch: u32) {
        assert!(
            matches!(
                used.outcome,
                UseOutcome::Stale { node: n, current_epoch: c, .. } if n == node && c == current_epoch
            ),
            "expected stale(node {node}) at epoch {current_epoch}, got {:?}",
            used.outcome
        );
        assert!(
            used.delivered.is_empty(),
            "a stale act delivers nothing: {:?}",
            used.delivered
        );
        assert_eq!(used.sent.len(), 1, "exactly one event: the stale");
        let (object, event) =
            grant::events::Stale::decode(&used.sent[0], None::<std::os::fd::OwnedFd>).unwrap();
        assert_eq!(object, 10, "stale addresses the grant handle");
        assert_eq!(event.node_id, node);
        assert_eq!(event.current_epoch, current_epoch);
        assert_eq!(event.retry_after_epoch, retry_after_epoch);
    }

    /// The node `key`'s click point in the fixture view: the centre of its
    /// bounds placed at SURFACE, in whole pixels.
    fn centre(x: u32, y: u32, width: u32, height: u32) -> (f64, f64) {
        (
            f64::from(SURFACE.x as u32 + x + width / 2),
            f64::from(SURFACE.y as u32 + y + height / 2),
        )
    }

    /// A current node is clicked at its centre in the view, as one use:
    /// move, press, release, and nothing on the wire.
    #[test]
    fn a_current_click_lands_on_the_node_centre_as_one_use() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let button = core_id(&fx.slot, "button");
        let used = fx.use_(click(button, fx.slot.epoch()));
        admitted(&used);
        let (x, y) = centre(2, 1, 10, 6);
        assert_eq!(
            used.delivered,
            vec![
                SeatInputKind::Motion { x, y },
                SeatInputKind::Button {
                    button: 0x110,
                    state: ButtonState::Pressed
                },
                SeatInputKind::Button {
                    button: 0x110,
                    state: ButtonState::Released
                },
            ]
        );
        assert!(used.sent.is_empty(), "an admitted click answers nothing");
    }

    /// A target-invalidating change between observation and act -- here the
    /// toolbar (and the button in it) is removed -- answers `stale` at the
    /// view's epoch now, and a click at the new epoch on a node that is
    /// still there is performed: the comparison is per node.
    #[test]
    fn a_changed_target_is_stale_and_an_unchanged_one_is_not() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        let field = core_id(&fx.slot, "field");
        fx.push(None, false);
        let now = fx.slot.epoch();
        assert!(now > observed);
        stale_at(&fx.use_(click(button, observed)), button, now);
        // The field was not touched by the toolbar's removal: its epoch is
        // still the observed one, so the old observation is still good.
        admitted(&fx.use_(click(field, observed)));
    }

    /// A change outside PRD Doc 2 §7's list -- focus moving onto the field --
    /// moves no node's epoch, so a click observed before it still lands.
    #[test]
    fn a_non_invalidating_change_leaves_the_click_current() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        fx.push(Some("field"), true);
        assert!(fx.slot.epoch() > observed);
        admitted(&fx.use_(click(button, observed)));
    }

    /// `type_into` needs the target to be the one focused node: focused, the
    /// text is delivered; focus elsewhere, it is `stale` though the node's
    /// epoch did not move, and nothing is delivered.
    #[test]
    fn type_into_needs_the_target_to_hold_focus() {
        let mut fx = NodeFixture::new(Some("field"), whole_realm);
        let field = core_id(&fx.slot, "field");
        let used = fx.use_(type_into(field, fx.slot.epoch()));
        admitted(&used);
        assert_eq!(
            used.delivered,
            vec![SeatInputKind::Text { text: "hi".into() }]
        );
        let observed = fx.slot.epoch();
        fx.push(Some("button"), true);
        let now = fx.slot.epoch();
        stale_at(&fx.use_(type_into(field, observed)), field, now);
    }

    /// P2.2.9: a field whose text is past one `value`'s 4,096 bytes carries it
    /// as `text_run` children. An edit in the second of them, past byte 4,096,
    /// is an edit of the text a `type_into` would land in: at the epoch the
    /// field was observed at it is `stale`, at the new one it is performed,
    /// and the button beside the field is as it was.
    #[test]
    fn an_edit_past_byte_4096_leaves_a_type_into_at_the_earlier_epoch_stale() {
        let typed = |tail: &str| {
            let mut t = app_tree(Some("field"), true);
            t.nodes.get_mut(&4).unwrap().role = NodeRole::MultilineTextInput as u32;
            for (id, text) in [(5, "a".repeat(4095) + "\n"), (6, tail.to_string())] {
                let mut run = TreeNode {
                    role: NodeRole::TextRun as u32,
                    ..TreeNode::default()
                };
                let key = format!("field\0{}", id - 4);
                run.properties
                    .insert(NodeProperty::SourceKey as u32, key.into_bytes());
                run.properties
                    .insert(NodeProperty::Value as u32, text.into_bytes());
                t.nodes.insert(id, run);
                t.nodes.get_mut(&4).unwrap().children.push(id);
            }
            t
        };
        let mut fx = NodeFixture::new(Some("field"), whole_realm);
        fx.push_tree(typed("Dear Ann"));
        let observed = fx.slot.epoch();
        let field = core_id(&fx.slot, "field");
        let button = core_id(&fx.slot, "button");
        fx.push_tree(typed("Dear Bob"));
        let now = fx.slot.epoch();
        assert_eq!(core_id(&fx.slot, "field"), field, "the same field");
        stale_at(&fx.use_(type_into(field, observed)), field, now);
        admitted(&fx.use_(type_into(field, now)));
        admitted(&fx.use_(click(button, observed)));
    }

    /// P2.3.4: a node pushed `in_transition` is refused `stale` whatever its
    /// epoch -- here the agent observed the very tree that marks it --
    /// naming the epoch it is expected to settle at, for both acts. The
    /// first transition the view sees has nothing measured, so that is the
    /// view's next epoch. Once a push carries it settled, a click at that
    /// epoch lands; and the next transition is expected one measured span
    /// after it begins.
    #[test]
    fn a_node_in_transition_is_stale_with_its_settle_epoch_and_lands_once_settled() {
        let moving = |focus: Option<&str>, key: &str| {
            let mut t = app_tree(focus, true);
            let id = if key == "button" { 3 } else { 4 };
            let n = t.nodes.get_mut(&id).unwrap();
            n.states.push(NodeState::InTransition as u32);
            n.states.sort_unstable();
            t
        };
        let mut fx = NodeFixture::new(Some("field"), whole_realm);
        let button = core_id(&fx.slot, "button");
        let field = core_id(&fx.slot, "field");
        fx.push_tree(moving(Some("field"), "button"));
        let began = fx.slot.epoch();
        stale_retry(&fx.use_(click(button, began)), button, began, began + 1);
        // The field is not moving: its click and its typing land.
        admitted(&fx.use_(click(field, began)));
        admitted(&fx.use_(type_into(field, began)));

        fx.push(Some("field"), true);
        let settled = fx.slot.epoch();
        admitted(&fx.use_(click(button, settled)));
        let span = settled - began;

        fx.push_tree(moving(Some("field"), "field"));
        let again = fx.slot.epoch();
        // The view's last span, since the field has none of its own.
        stale_retry(
            &fx.use_(type_into(field, again)),
            field,
            again,
            again + span,
        );
        let used = fx.use_(click(field, again));
        stale_retry(&used, field, again, again + span);
        // What the flight recorder is told (P2.3.7): why, and the view's
        // counters, which saw both transitions and the one settle.
        let UseOutcome::Stale { cause, counts, .. } = used.outcome else {
            unreachable!("stale_retry checked it")
        };
        assert_eq!(cause.labels().collect::<Vec<_>>(), ["in_transition"]);
        assert_eq!((counts.transitions, counts.settled), (2, 1));
    }

    /// An `expected_epoch` above the view's epoch is fatal, decided by the
    /// compare-and-swap before anything is spent or delivered, and nothing
    /// goes on the wire (the connection's goodbye is the dispatcher's).
    #[test]
    fn an_expected_epoch_ahead_of_the_view_is_fatal() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let button = core_id(&fx.slot, "button");
        let ahead = fx.slot.epoch() + 1;
        let used = fx.use_(click(button, ahead));
        assert!(
            matches!(
                used.outcome,
                UseOutcome::Fatal {
                    violation: UseViolation::EpochAhead { expected_epoch },
                    spent_once: false,
                    attention_claimed: false,
                    ..
                } if expected_epoch == ahead
            ),
            "{:?}",
            used.outcome
        );
        assert!(used.delivered.is_empty() && used.sent.is_empty());
    }

    /// Under a `node:` grant the target must be in the granted subtree: a
    /// node outside it is refused `not_granted` and never compared, and so
    /// is a node the tree no longer holds, even one that was inside.
    #[test]
    fn a_node_grant_reaches_only_targets_in_its_subtree() {
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        let field = core_id(&fx.slot, "field");
        admitted(&fx.use_(click(button, observed)));
        refused_not_granted(&fx.use_(click(field, observed)));
        fx.push(None, false);
        refused_not_granted(&fx.use_(click(button, observed)));
    }

    // -- reveal_node (P2.3.9) -------------------------------------------------

    fn reveal(node: u32, expected_epoch: u32) -> UseKind {
        UseKind::RevealNode(NodeAct {
            node,
            expected_epoch,
        })
    }

    /// [`app_tree`] scrolled: the toolbar's button is far below the surface's
    /// lower edge, so no part of it is in the view.
    fn below_the_fold() -> Tree {
        let mut tree = app_tree(None, true);
        tree.nodes.get_mut(&3).unwrap().bounds = Some(Bounds {
            x: 2,
            y: 4_000,
            width: 10,
            height: 6,
        });
        tree
    }

    /// The one way a reveal is judged unlike a click: a node with no point in
    /// the view is what it is for. The same node at the same epoch is `stale`
    /// for `click_node`, and for `reveal_node` the shim is handed the node's
    /// own source key, once, and nothing is said on the wire. The grant's
    /// pointer does not move: a later button lands where it last was.
    #[test]
    fn a_reveal_reaches_a_node_the_click_cannot_and_moves_no_pointer() {
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        admitted(&fx.use_(motion(16.0, 14.0)));
        fx.push_tree(below_the_fold());
        let now = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        stale_at(&fx.use_(click(button, now)), button, now);
        let used = fx.use_(reveal(button, now));
        admitted(&used);
        assert_eq!(
            used.delivered,
            vec![SeatInputKind::RevealNode {
                source_key: b"button".to_vec()
            }]
        );
        assert!(used.sent.is_empty(), "an admitted reveal answers nothing");
        assert_eq!(
            fx.use_(press()).delivered.first(),
            Some(&SeatInputKind::Motion { x: 16.0, y: 14.0 }),
            "the reveal left the grant's pointer alone"
        );
        // A node in view is a legal target too.
        let toolbar = core_id(&fx.slot, "toolbar");
        assert_eq!(fx.use_(reveal(toolbar, now)).delivered.len(), 1);
    }

    /// At a stale epoch a reveal is answered `stale` as a click is, and the
    /// app is not asked: the target moved, is gone, or is in transition (and
    /// then the answer names when it is expected to settle).
    #[test]
    fn a_stale_reveal_is_answered_stale_and_asks_the_app_nothing() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        fx.push_tree(below_the_fold());
        let now = fx.slot.epoch();
        stale_at(&fx.use_(reveal(button, observed)), button, now);

        let mut moving = below_the_fold();
        let states = &mut moving.nodes.get_mut(&3).unwrap().states;
        states.push(NodeState::InTransition as u32);
        fx.push_tree(moving);
        let began = fx.slot.epoch();
        stale_retry(&fx.use_(reveal(button, began)), button, began, began + 1);

        fx.push(None, false);
        let gone = fx.slot.epoch();
        stale_at(&fx.use_(reveal(button, gone)), button, gone);
    }

    /// A reveal without the verb is refused `not_granted`, and so is one
    /// through a handle that never resolved `granted`.
    #[test]
    fn a_reveal_without_the_verb_is_refused() {
        let mut fx = NodeFixture::with_verbs(
            None,
            whole_realm,
            Verb::OBSERVE | Verb::ACTUATE_TEXT | Verb::LAYOUT_ARRANGE,
        );
        let button = core_id(&fx.slot, "button");
        let now = fx.slot.epoch();
        refused_not_granted(&fx.use_(reveal(button, now)));
        let mut fx = NodeFixture::new(None, whole_realm);
        refused_not_granted(&fx.use_as(reveal(button, now), None));
    }

    /// After a revocation a reveal is refused `revoked`, and a stale one is
    /// too: authority is judged first, so it learns nothing of the node.
    #[test]
    fn a_reveal_after_a_revocation_is_refused_revoked() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let button = core_id(&fx.slot, "button");
        let observed = fx.slot.epoch();
        fx.push_tree(below_the_fold());
        assert!(fx.grants.revoke(fx.row));
        for epoch in [fx.slot.epoch(), observed] {
            let used = fx.use_(reveal(button, epoch));
            assert!(
                matches!(
                    used.outcome,
                    UseOutcome::Refused {
                        code: Refusal::Revoked,
                        ..
                    }
                ),
                "{:?}",
                used.outcome
            );
            assert!(used.delivered.is_empty());
        }
    }

    /// Under a `node:` grant only a node of the granted subtree can be
    /// revealed. One outside it is refused `not_granted`, whether the epoch
    /// is current or stale, and so is one the tree no longer holds.
    #[test]
    fn a_node_grant_reveals_only_nodes_of_its_subtree() {
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let button = core_id(&fx.slot, "button");
        let field = core_id(&fx.slot, "field");
        let window = core_id(&fx.slot, "window");
        let observed = fx.slot.epoch();
        admitted(&fx.use_(reveal(button, observed)));
        refused_not_granted(&fx.use_(reveal(field, observed)));
        refused_not_granted(&fx.use_(reveal(window, observed)));
        fx.slot.bump(EpochCause::Geometry);
        refused_not_granted(&fx.use_(reveal(field, observed)));
        fx.push(None, false);
        refused_not_granted(&fx.use_(reveal(button, observed)));
    }

    /// A node the core cannot name to the shim -- its record has no source
    /// key, or shares it with another record -- is admitted and nothing is
    /// delivered: the shim is never asked about a node it may not mean.
    #[test]
    fn a_node_without_a_key_of_its_own_is_admitted_and_nothing_is_asked() {
        let key = NodeProperty::SourceKey as u32;
        let mut fx = NodeFixture::new(None, whole_realm);
        let field = core_id(&fx.slot, "field");
        for (what, rekey) in [
            ("no key", None),
            ("the button's key", Some(b"button".to_vec())),
        ] {
            let mut tree = app_tree(None, true);
            let props = &mut tree.nodes.get_mut(&4).unwrap().properties;
            match rekey {
                Some(k) => props.insert(key, k),
                None => props.remove(&key),
            };
            fx.push_tree(tree);
            // The two nodes there is no doubt about, and whichever id the
            // field has now: the one that is neither, nor the root.
            let tree = fx.slot.tree().unwrap();
            let named: Vec<u32> = ["window", "toolbar"]
                .iter()
                .map(|k| core_id(&fx.slot, k))
                .collect();
            let leaves: Vec<u32> = tree
                .nodes
                .keys()
                .copied()
                .filter(|id| !named.contains(id))
                .filter(|id| fx.slot.source_key(*id).is_none())
                .collect();
            let expected = if what == "no key" { 1 } else { 2 };
            assert_eq!(leaves.len(), expected, "{what}: {leaves:?} (was {field})");
            let now = fx.slot.epoch();
            for id in leaves {
                let used = fx.use_(reveal(id, now));
                admitted(&used);
                assert!(used.delivered.is_empty(), "{what}: {:?}", used.delivered);
                assert!(used.sent.is_empty());
            }
        }
    }

    /// An `expected_epoch` the view never had is fatal, on `click_node`'s
    /// terms.
    #[test]
    fn a_reveal_ahead_of_the_view_is_fatal() {
        let mut fx = NodeFixture::new(None, whole_realm);
        let button = core_id(&fx.slot, "button");
        let used = fx.use_(reveal(button, fx.slot.epoch() + 1));
        assert!(matches!(
            used.outcome,
            UseOutcome::Fatal {
                violation: UseViolation::EpochAhead { .. },
                ..
            }
        ));
        assert!(used.delivered.is_empty() && used.sent.is_empty());
    }

    /// GHSA-27vv-7chx-fj7h: the refused-use ceiling counts what was judged
    /// and not performed -- out of scope and `stale` alike -- and nothing
    /// that was performed.
    #[test]
    fn the_refused_use_ceiling_counts_refused_and_stale_uses_only() {
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        let performed = fx.use_(click(button, observed));
        admitted(&performed);
        let outside = fx.use_(motion(0.0, 0.0));
        refused_not_granted(&outside);
        fx.slot.bump(EpochCause::Geometry);
        let stale = fx.use_(click(button, observed));
        assert!(matches!(stale.outcome, UseOutcome::Stale { .. }));

        let now = Instant::now();
        let ceiling = REFUSED_USES_PER_SEC.get();
        let mut fresh = Chokepoint::new();
        for i in 0..ceiling {
            let one = if i % 2 == 0 { &outside } else { &stale };
            assert!(fresh.within_refused_use_ceiling(&one.outcome, now), "{i}");
            assert!(fresh.within_refused_use_ceiling(&performed.outcome, now));
        }
        assert!(!fresh.within_refused_use_ceiling(&stale.outcome, now));
        assert!(!fresh.within_refused_use_ceiling(&outside.outcome, now));
        assert!(fresh.within_refused_use_ceiling(&performed.outcome, now));
    }

    // -- P2.3.3: the compare-and-swap at the single chokepoint ----------------

    /// What one iteration of the race harness changes about its target
    /// between the observation and the act: one class per PRD Doc 2 §7
    /// target-invalidating entry, plus the layout change that moves every
    /// node at once (D-018(5)).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Mutation {
        Geometry,
        Role,
        Disabled,
        Hidden,
        TextValue,
        Reparent,
        Removal,
        Layout,
    }

    impl Mutation {
        const ALL: [Mutation; 8] = [
            Mutation::Geometry,
            Mutation::Role,
            Mutation::Disabled,
            Mutation::Hidden,
            Mutation::TextValue,
            Mutation::Reparent,
            Mutation::Removal,
            Mutation::Layout,
        ];
    }

    /// The race harness's app: a window holding a panel and a text field,
    /// the panel holding a button. Every attribute a mutation flips is a
    /// field here, so a tree is a pure function of this value and each
    /// iteration flips exactly one of them.
    #[derive(Debug, Clone, Copy, Default)]
    struct RaceApp {
        button_x: i32,
        button_link: bool,
        button_disabled: bool,
        button_hidden: bool,
        button_in_panel: bool,
        button_present: bool,
        field_value: u32,
    }

    impl RaceApp {
        fn tree(self) -> Tree {
            let node = |key: &str, role: NodeRole, (x, y, w, h), states: Vec<u32>, children| {
                let mut n = TreeNode {
                    role: role.to_wire(),
                    bounds: Some(Bounds {
                        x,
                        y,
                        width: w,
                        height: h,
                    }),
                    states,
                    children,
                    ..TreeNode::default()
                };
                n.properties
                    .insert(NodeProperty::SourceKey as u32, key.as_bytes().to_vec());
                n
            };
            let mut nodes = BTreeMap::new();
            let button_here =
                |in_panel: bool| self.button_present && self.button_in_panel == in_panel;
            let mut window_children = vec![2, 4];
            if button_here(false) {
                window_children.push(3);
            }
            nodes.insert(
                1,
                node(
                    "window",
                    NodeRole::Window,
                    (0, 0, 48, 32),
                    vec![],
                    window_children,
                ),
            );
            nodes.insert(
                2,
                node(
                    "panel",
                    NodeRole::Group,
                    (0, 0, 48, 12),
                    vec![],
                    if button_here(true) { vec![3] } else { vec![] },
                ),
            );
            if self.button_present {
                let mut states = Vec::new();
                if self.button_disabled {
                    states.push(NodeState::Disabled as u32);
                }
                if self.button_hidden {
                    states.push(NodeState::Hidden as u32);
                }
                states.sort_unstable();
                let role = if self.button_link {
                    NodeRole::Link
                } else {
                    NodeRole::Button
                };
                nodes.insert(
                    3,
                    node("button", role, (self.button_x, 2, 8, 6), states, vec![]),
                );
            }
            let mut field = node(
                "field",
                NodeRole::TextInput,
                (0, 16, 48, 10),
                vec![NodeState::Focused as u32],
                vec![],
            );
            field.properties.insert(
                NodeProperty::Value as u32,
                format!("v{}", self.field_value).into_bytes(),
            );
            nodes.insert(4, field);
            Tree { root: 1, nodes }
        }
    }

    /// **P2.3.3's acceptance: the deterministic race harness.** On each of
    /// 1000 iterations the agent observes (reads the view's epoch and its
    /// target's id), a mutation of one target-invalidating class is
    /// injected, and the agent acts at the epoch it observed. Every act must
    /// be answered `stale` and deliver nothing -- **zero false accepts, which
    /// is the property, not a rate**. The classes rotate, so each of PRD
    /// Doc 2 §7's entries and the layout change is exercised 125 times.
    ///
    /// The harness is discriminating, not merely red-free: every iteration
    /// also re-acts at the epoch the view has *after* the mutation (the
    /// positive control, D12's absence rule), and that act must be performed.
    /// So a stale answer is the mutation's doing, never a target the harness
    /// could not have hit anyway. A removed target has no positive control --
    /// there is nothing left to act on -- and is put back for the next
    /// iteration.
    #[test]
    fn a_mutation_between_observe_and_act_is_stale_every_time() {
        const ITERATIONS: usize = 1000;
        let mut app = RaceApp {
            button_x: 2,
            button_in_panel: true,
            button_present: true,
            ..RaceApp::default()
        };
        // A rate high enough that the positive controls are never the
        // bucket's to refuse: what is measured here is the comparison.
        let mut fx = NodeFixture::new(None, whole_realm);
        fx.push_tree(app.tree());
        let mut false_accepts = 0usize;
        let mut controls = 0usize;
        let mut failed_controls = 0usize;
        let mut per_class = BTreeMap::new();
        for i in 0..ITERATIONS {
            let class = Mutation::ALL[i % Mutation::ALL.len()];
            // Observe.
            let observed = fx.slot.epoch();
            let button = core_id(&fx.slot, "button");
            let field = core_id(&fx.slot, "field");
            // Inject.
            let (target, act): (u32, fn(u32, u32) -> UseKind) = match class {
                Mutation::TextValue => (field, type_into),
                _ => (button, click),
            };
            match class {
                Mutation::Geometry => app.button_x = if app.button_x == 2 { 20 } else { 2 },
                Mutation::Role => app.button_link = !app.button_link,
                Mutation::Disabled => app.button_disabled = !app.button_disabled,
                Mutation::Hidden => app.button_hidden = !app.button_hidden,
                Mutation::TextValue => app.field_value += 1,
                Mutation::Reparent => app.button_in_panel = !app.button_in_panel,
                Mutation::Removal => app.button_present = false,
                Mutation::Layout => {}
            }
            if class == Mutation::Layout {
                fx.slot.bump(EpochCause::Geometry).unwrap();
            } else {
                fx.push_tree(app.tree());
            }
            // Act at the observed epoch: stale, nothing delivered, exactly
            // one `stale` on the wire naming the target.
            let used = fx.use_(act(target, observed));
            let stale = matches!(used.outcome, UseOutcome::Stale { node, .. } if node == target)
                && used.delivered.is_empty()
                && used.sent.len() == 1;
            if !stale {
                false_accepts += 1;
                eprintln!("iteration {i} ({class:?}): {:?}", used.outcome);
            }
            *per_class.entry(format!("{class:?}")).or_insert(0usize) += 1;
            // The positive control, at the epoch the agent would observe now.
            if class == Mutation::Removal {
                app.button_present = true;
                fx.push_tree(app.tree());
            } else {
                // Observed again, as an agent told `stale` would: a role
                // change or a move to a new parent can re-identify the node
                // (P2.2.1), so its id is read afresh, by its source key.
                let key = if class == Mutation::TextValue {
                    "field"
                } else {
                    "button"
                };
                let target = core_id(&fx.slot, key);
                let used = fx.use_(act(target, fx.slot.epoch()));
                if !matches!(used.outcome, UseOutcome::Admitted { .. }) || used.delivered.is_empty()
                {
                    failed_controls += 1;
                }
                controls += 1;
            }
        }
        assert_eq!(
            false_accepts, 0,
            "zero false accepts over {ITERATIONS} races"
        );
        assert_eq!(failed_controls, 0, "every positive control is performed");
        assert_eq!(per_class.len(), Mutation::ALL.len(), "every class ran");
        assert!(per_class
            .values()
            .all(|&n| n == ITERATIONS / Mutation::ALL.len()));
        assert_eq!(controls, ITERATIONS - ITERATIONS / Mutation::ALL.len());
    }

    /// **Authority first, then staleness.** A stale act through a grant
    /// that is revoked, that never resolved, or whose row lacks the act's
    /// verb is refused that, on the refusal voice, and is never answered
    /// `stale`: a holder whose
    /// authority is gone learns nothing of whether the node changed.
    #[test]
    fn a_stale_act_without_authority_is_refused_never_stale() {
        // Revoked.
        let mut fx = NodeFixture::new(None, whole_realm);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        fx.push(None, false);
        assert!(fx.grants.revoke(fx.row));
        let used = fx.use_(click(button, observed));
        assert!(
            matches!(
                used.outcome,
                UseOutcome::Refused {
                    code: Refusal::Revoked,
                    ..
                }
            ),
            "{:?}",
            used.outcome
        );
        assert!(used.delivered.is_empty());
        let (_, refused) =
            grant::events::Refused::decode(&used.sent[0], None::<std::os::fd::OwnedFd>).unwrap();
        assert_eq!(refused.code, Refusal::Revoked);
        // Never granted: no row behind the handle.
        let mut fx = NodeFixture::new(None, whole_realm);
        let observed = fx.slot.epoch();
        let button = core_id(&fx.slot, "button");
        fx.push(None, false);
        refused_not_granted(&fx.use_as(click(button, observed), None));
        // A verb the row does not hold: not_granted, not stale -- the focus
        // moved, which would make this `type_into` stale under a row that
        // held `actuate_text`.
        let mut fx = NodeFixture::with_verbs(
            Some("field"),
            whole_realm,
            Verb::OBSERVE | Verb::ACTUATE_POINTER,
        );
        let field = core_id(&fx.slot, "field");
        let observed = fx.slot.epoch();
        fx.push(Some("button"), true);
        refused_not_granted(&fx.use_(type_into(field, observed)));
    }

    /// **The compare-and-swap is never partly applied.** A stale click
    /// delivers no move (the pointer is not moved to the stale point), no
    /// press and no release; a later button on the same grant still lands
    /// where the grant last put the pointer, not at the stale node.
    #[test]
    fn a_stale_click_moves_nothing() {
        let mut fx = NodeFixture::new(None, NodeFixture::toolbar);
        let button = core_id(&fx.slot, "button");
        admitted(&fx.use_(motion(16.0, 14.0)));
        let observed = fx.slot.epoch();
        fx.push_tree({
            let mut tree = app_tree(None, true);
            tree.nodes.get_mut(&3).unwrap().bounds = Some(Bounds {
                x: 4,
                y: 1,
                width: 10,
                height: 6,
            });
            tree
        });
        let now = fx.slot.epoch();
        stale_at(&fx.use_(click(button, observed)), button, now);
        let used = fx.use_(press());
        admitted(&used);
        assert_eq!(
            used.delivered.first(),
            Some(&SeatInputKind::Motion { x: 16.0, y: 14.0 }),
            "the grant's pointer is where its last admitted move put it"
        );
    }
}
