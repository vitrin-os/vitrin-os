// SPDX-License-Identifier: MPL-2.0
//! **Obligations the chokepoint owes** (P2.6.6's prerequisite, issue #343):
//! the ledger of designation asks that were admitted and whose one terminal
//! has not been produced yet.
//!
//! # Why this exists
//!
//! [`crate::enforcement::Chokepoint::enforce_use`] completes every admitted
//! operation **inside the call**. A capture renders, an actuation reaches its
//! sink, a launch forks; `UseOutcome::Admitted` is returned afterwards and its
//! fields describe what happened. That is deliberate, and the launch arm's own
//! docs argue it: `launched` is a terminal whose *failure* is discovered in
//! the fork, so deferring it would mean replying success and finding out
//! afterwards.
//!
//! A designation cannot fit that shape. `vitrin_powerbox.request_file` is
//! admitted the moment the authority chain says this principal may ask; its
//! terminal — a designated fd, or a refusal — arrives when a **human** has
//! finished browsing. Seconds. Possibly never.
//!
//! So an admitted ask mints a [`DesignationTicket`] here, and the terminal is
//! produced later by redeeming it.
//!
//! # What a ticket is, and what it is emphatically not
//!
//! **A ticket is a name, never an answer.** Every field on it names something
//! the chokepoint already judged — which connection, which facet, which grant
//! row, which principal, which realm. None of them is the authority decision,
//! and there is no method here that turns one into authority.
//!
//! That is the difference between this type and its two in-tree precedents.
//! [`crate::attention::Exemption`] and `vitrin-realm-init`'s `RungsEntered`
//! are both spent microseconds after they are minted, inside one call, so
//! they may safely *carry a decision*. A ticket lives across seconds of human
//! time, during which a grant can be revoked, expire, or have its realm die.
//! Holding a decision across that gap is precisely the "an fd delivered under
//! a grant that no longer exists" hazard, and a delivered descriptor is
//! kernel authority the core **cannot recall**. So the answer is re-derived
//! from the live table at the instant of delivery, and the ticket contributes
//! only the names that query needs.
//!
//! Four properties are taken from those precedents unchanged:
//!
//! 1. **Private fields, one mint site.** Nothing outside this module can
//!    construct a ticket.
//! 2. **It carries the thing, not a number beside it.** `RungsEntered` learned
//!    this expensively: its first shape held a `u32` the ledger was *told*, so
//!    `entering(1)` beside a rung-4 ruleset compiled.
//! 3. **Neither `Copy` nor `Clone`, consumed by value.** [`Ledger::take`]
//!    removes the ticket and hands it over, and redemption consumes it — so a
//!    second redemption is a *compile error*, not a runtime guard.
//! 4. **`#[must_use]`** for the opposite mistake: minting one and forgetting
//!    to spend it is a client waiting forever.
//!
//! # Three things this module refuses to hold
//!
//! - **No descriptor.** The ledger never holds an open fd, so an outstanding
//!   obligation cannot pin a file open. The fd does not exist until the
//!   redemption has already re-judged the grant — see [`Redeemed`].
//! - **No authority answer.** See above.
//! - **No clock.** Deadlines arrive as an `Instant` from the caller, on this
//!   crate's usual terms.
//!
//! # Nothing in the shipped tree calls this yet, and that is the honest state
//!
//! This module is the **enforcement half** of issue #343 and it landed before
//! its callers. `crate::enforcement` does not mint a ticket yet — a
//! `UseKind::Designate` is still refused `internal` by the arm that has always
//! refused it — and `crate::session` does not sweep or redeem. The picker that
//! would raise a card (P2.6.6, issue #190) does not exist at all.
//!
//! So the `allow` below is a statement, not a convenience: **every item here
//! is exercised by this module's own tests and by nothing else in the binary.**
//! It is written at the module rather than per item so that removing it is one
//! edit on the day the chokepoint wires this up, and so a reader cannot mistake
//! a scattering of per-item allows for individual judgements about each.
//!
//! Hold this module to "proven mechanism, not in service", exactly as
//! `consent`'s interactive panel (issue #341) is held. What its tests prove is
//! that the ledger's rules are the ones written above; they prove nothing about
//! anything reaching them.
//!
//! # Four questions issue #343 had to answer, answered here
//!
//! Recorded at the site rather than only in a tracker, because each is a
//! constraint on the code that redeems these tickets and a reader of that code
//! is the one who needs them.
//!
//! **1. Which route carries the descriptor to the agent.** Not `Outbox`.
//! `vitrin_ipc`'s outbox refuses fds by a written decision, whose stated
//! ground is that "everything version 1 pushes this way is pure wire bytes,
//! and the one event that carries an fd is a reply". A `designated` event is
//! `since="2"` and is by construction *not* a reply to the message in flight,
//! so that decision does not cover this case — but widening the outbox to
//! carry descriptors would put an fd-bearing queue behind every push in the
//! core, to serve one event. **The redemption instead owns the connection at
//! the moment it delivers** and writes through the same one-fd-per-frame path
//! `capture` already uses for sealed frame memfds. That keeps fd delivery on
//! exactly two call sites in the core rather than latent on every push, and it
//! is why this ledger deliberately holds **no descriptor**: nothing here can
//! pin a file open while it waits for a queue.
//!
//! **2. Whether a deferred use holds `consent_held` for its whole life.** Yes
//! for the asking principal's actuation and layout uses: the chokepoint is
//! handed [`Ledger::owes`] with every use and refuses them until the ticket
//! leaves the ledger (GHSA-pxmp-cjfm-w3pm: the IDL said so and nothing asked).
//! No for a further *ask*:
//! `UseKind::Designate` stays outside `contends_for_attention`, which is what
//! `each_use_kind_answers_every_classification_predicate_as_documented` pins.
//! The
//! IDL left `preempted` and `consent_held` open for designation until P2.6.6
//! closed the set: a designation ask is never refused either, and a second
//! card for one human is answered by `busy` on the facet, after admission.
//!
//! **3. Who sends the realm's copy, and under what check** (owner scope call,
//! 2026-09-07: decided here, and the core's half implemented by P2.6.6 /
//! issue #190 -- `session.rs` writes `vitrin_shim_session.designation` to
//! the realm's shim; P2.6.7 / issue #191 is the shim's relay of that frame
//! to the app, which is the shim's and not this module's). The IDL
//! requires the *same* descriptor to reach the realm's shim as
//! `vitrin_shim_session.designation`, and the agent's copy is the explicitly
//! optional one. **The decision: one `openat2`, one descriptor, `dup`'d for
//! the second receiver — never two opens.** Two opens are two race windows and
//! can yield two different inodes, which would make the single `(st_dev,
//! st_ino)` pair this obligation journals a claim about only one of them. The
//! realm's copy is sent by the redemption caller, after [`Redeemed`] exists
//! and therefore after the grant and the realm have both been re-judged —
//! **the shim half must not be sent on a bare transport `Ok`**, because
//! `enforce_use` answers a revoked grant with `Ok(UseOutcome::Refused)` and a
//! delivery gated on `Result::Ok` would hand a descriptor to an app under a
//! grant that had just been killed.
//!
//! **4. Terminal ordering under pipelining — open, and named.** The IDL says
//! terminals pair in request order. A `capacity` refusal for a second ask is
//! sent inside its own dispatch turn while the first ask's terminal is still
//! owed, so the second terminal precedes the first on the wire. That is a
//! genuine inversion and it is **not fixed here**: closing it needs either
//! per-facet terminal-ordering state the chokepoint does not have, or a
//! paired IDL and prose amendment widening the ordering carve-out. Both are
//! larger than this issue and one of them is a protocol change. Recorded so
//! the next reader meets it as a known gap rather than discovering it from a
//! client that pairs positionally.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::grants::{GrantId, RealmId};
use crate::identity::PrincipalIdentity;
use crate::petitions::{ConnectionId, CoolDowns};

/// The core's id for one designation.
///
/// `u32` because that is the wire width of
/// `vitrin_powerbox.designated.designation_id`. Minted from 1, monotonic, and
/// **never reused**, so a stale id names nothing rather than naming something
/// new.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DesignationId(u32);

impl DesignationId {
    /// The wire value.
    pub(crate) fn get(self) -> u32 {
        self.0
    }

    /// Test-only: a name without an obligation behind it, so unit tests of
    /// pure consumers (the chokepoint's arm, the journal's entry shape) need
    /// not stand up a ledger. Never available outside `cfg(test)`: outside
    /// tests, ids are minted by [`Ledger::open`] and nowhere else, which is
    /// what makes "never reused" a property rather than a convention.
    #[cfg(test)]
    pub(crate) fn from_u32_for_test(raw: u32) -> Self {
        Self(raw)
    }
}

impl std::fmt::Display for DesignationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "designation-{}", self.0)
    }
}

/// Which of the powerbox's two asks this is.
///
/// The payload `UseKind::Designate` did not carry. `mode` rides `File`
/// because `request_file` takes one on the wire and `request_dir` does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AskedFor {
    /// `request_file`: the mode the picker would open as. The human may
    /// narrow it, and the terminal carries the effective answer — so this is
    /// a ceiling, never a promise.
    File { write: bool },
    /// `request_dir`: a subtree, delivered as a directory fd. No mode
    /// argument exists on the wire.
    Dir,
}

/// What a timeout does to a `once` rung the ask already spent.
///
/// **Owner decision, 2026-09-07.** An explicit cancel *always* spends the
/// rung: the human was asked, they answered, and the answer was no. What a
/// **timeout** does — nobody touched the card at all — is configurable,
/// because the two readings are both defensible and the cost falls in
/// different places.
///
/// The default is [`Self::Spends`], which is also what the code does today
/// with no restore path at all: `commit_use` marks the row `Spent` at
/// admission, fail-closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TimeoutPolicy {
    /// A timed-out ask spends the rung, exactly as a cancel does. The agent
    /// must petition again and the human must approve again.
    ///
    /// Fail-closed, and it is the only option that needs no way to move a
    /// grant row *back* to `Active` — so it is the default.
    #[default]
    Spends,
    /// A timed-out ask restores the rung it spent, so a human who walked away
    /// has not cost the agent its grant.
    ///
    /// **The cost, stated rather than buried.** With this set, an agent whose
    /// ask times out may ask again. `busy` allows only one outstanding
    /// designation per principal, so the rate is bounded by the deadline
    /// rather than by the rate ceiling: one card per deadline, indefinitely,
    /// for the life of the grant. At a 30-second deadline that is 120 cards an
    /// hour, each of which takes the screen. It is a far weaker version of the
    /// unbounded-picker problem that not spending at admission would create,
    /// but it is not zero, and a deployment choosing this should know it is
    /// choosing it.
    Restores,
}

/// **The obligation one admitted designation ask minted.**
///
/// Not authority, and it cannot become authority: see this module's docs.
#[must_use = "an admitted designation owes exactly one terminal; a dropped \
              ticket is a client waiting forever"]
#[derive(Debug)]
pub(crate) struct DesignationTicket {
    id: DesignationId,
    /// The connection the ask arrived on. Carried so a redemption can only
    /// ever address the peer that asked — `ConnectionId`s are never reused,
    /// so a stale one resolves to nothing rather than to somebody else.
    connection: ConnectionId,
    /// The `vitrin_powerbox` facet object the ask arrived on.
    facet_id: u32,
    /// The `vitrin_grant` handle a refusal is addressed to.
    grant_wire_id: u32,
    /// The row the chain judged.
    grant: GrantId,
    /// The verifier-canonical identity bound at `hello`.
    principal: PrincipalIdentity,
    /// **The realm the grant named, at the instant the ask was admitted.**
    ///
    /// Load-bearing, and the reason is a hole none of this issue's three
    /// candidate designs caught. `session::close_realm` clears the clipboard
    /// slot when a realm dies — its comment says the slot "cannot outlive the
    /// realm that authored its bytes" and that an outstanding promotion "is
    /// abandoned on the same line" — and it touches **no grant row**. So a
    /// liveness query alone answers `Live` for a grant over a realm that is
    /// gone. Worse, a *declared* realm keeps its id across a process death,
    /// so the same `RealmId` can name a new process after a relaunch: the
    /// human's editor crashes mid-pick, they restart it, they confirm, and
    /// the descriptor lands in a process they never approved.
    ///
    /// Carrying the realm is half the fix; the other half is that redemption
    /// asks whether *this* realm is still the live one — see [`Redeemed`].
    realm: RealmId,
    /// Which ask it was.
    ask: AskedFor,
    /// **Whether the admission that minted this ticket spent a `once` rung.**
    ///
    /// The sharpest fact in this whole problem, and it is invisible from the
    /// documentation. `GrantTable::commit_use` sets a `once` row's liveness to
    /// `Spent` **at admission**, before the operation, and `refusal_for` maps
    /// `Spent` to `RefusalReason::Expired`. So by the table's own reckoning a
    /// `once` designation grant is already dead at the moment its ticket is
    /// minted, and a redemption that naively re-asked the table would refuse
    /// **every single-use designation, always**.
    ///
    /// This field is what lets the redemption tell "this row reads `Spent`
    /// because *I* spent it" from "this row died". It is carried as a fact on
    /// the ticket rather than inferred at redemption, so the forgiveness can
    /// only ever apply to the one ticket that earned it — never to any other
    /// ticket that happens to name the same row.
    spent_once: bool,
    /// When this obligation dies unredeemed.
    deadline: Instant,
    /// Whether its picker has been on screen. See [`Ledger::mark_shown`].
    shown: bool,
}

impl DesignationTicket {
    pub(crate) fn id(&self) -> DesignationId {
        self.id
    }
    pub(crate) fn connection(&self) -> ConnectionId {
        self.connection
    }
    pub(crate) fn facet_id(&self) -> u32 {
        self.facet_id
    }
    pub(crate) fn grant_wire_id(&self) -> u32 {
        self.grant_wire_id
    }
    pub(crate) fn grant(&self) -> GrantId {
        self.grant
    }
    pub(crate) fn principal(&self) -> &PrincipalIdentity {
        &self.principal
    }
    pub(crate) fn realm(&self) -> &RealmId {
        &self.realm
    }
    pub(crate) fn ask(&self) -> AskedFor {
        self.ask
    }
    pub(crate) fn spent_once(&self) -> bool {
        self.spent_once
    }
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }
}

/// Why an admitted ask raised no picker.
///
/// Reachable only **after** the authority chain said yes and **inside** the
/// dispatch turn. Deliberately not `crate::enforcement::Refusal`, on
/// `LaunchRefusal`'s precedent: letting a mechanism name an authority code
/// would let the embedder invent an authority answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenRefusal {
    /// This principal already owes a terminal. The IDL's `refusal.busy`:
    /// at most one at a time, because two cards stacked in front of one human
    /// is the consent-fatigue shape.
    Busy,
    /// The ledger is at its resource bound.
    Full,
}

/// The most obligations the ledger will hold at once, across all principals.
///
/// A **resource bound**, not the IDL's single-picker rule — that one is per
/// principal and is [`OpenRefusal::Busy`]. This is the backstop that stops a
/// ledger growing with peers, and it is deliberately small: more than a
/// handful of outstanding designations is not a session anyone is having.
const MAX_OUTSTANDING: usize = 8;

/// How long a principal waits after an ask that raised no card.
///
/// Long enough that such asks cost the loop next to nothing, short enough that
/// a directory that has just been repaired can be asked for again.
pub(crate) const UNRAISED_HOLD: Duration = Duration::from_secs(1);

/// Why a redemption did not deliver.
///
/// Every variant is a fact about the world at the instant of delivery, and
/// none of them is recoverable by retrying with the same ticket — the ticket
/// is consumed either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Undelivered {
    /// The grant was revoked, expired, or spent by something other than this
    /// ticket. **The case this whole module is shaped around.**
    AuthorityDied,
    /// The realm the grant named is gone, or the id now names a different
    /// process. See [`DesignationTicket::realm`].
    RealmDied,
    /// Nobody redeemed it before its deadline.
    TimedOut,
    /// The connection went away.
    ConnectionGone,
}

/// A redemption the ledger judged deliverable.
///
/// **Holding one means the grant and the realm were both re-checked and both
/// answered yes**, and it is the only value in this crate that says so. It is
/// produced solely by [`Ledger::redeem`], consumes the ticket, and is itself
/// neither `Copy` nor `Clone` — so the "we checked" claim cannot be made
/// twice from one check, and cannot be made at all without a check having
/// happened.
///
/// **No descriptor has been opened at this point, and that ordering is the
/// point.** The caller opens the file *after* holding one of these, so a
/// revoked grant does not merely fail to send an fd — it never causes the
/// core to touch the human's filesystem at all.
#[must_use = "a judged redemption that is dropped is a terminal the client \
              never receives"]
#[derive(Debug)]
pub(crate) struct Redeemed {
    ticket: DesignationTicket,
}

impl Redeemed {
    pub(crate) fn ticket(&self) -> &DesignationTicket {
        &self.ticket
    }
    /// Consume the judgement and take the ticket back out.
    pub(crate) fn into_ticket(self) -> DesignationTicket {
        self.ticket
    }
}

/// What the ledger needs to know about the world to judge a redemption.
///
/// A trait rather than two closures so the two questions are answered from
/// one place by one owner, and so this module can be tested without a grant
/// table or a realm registry.
pub(crate) trait Liveness {
    /// Is this grant row still usable by this principal for this verb?
    ///
    /// `spent_by_this_ticket` is [`DesignationTicket::spent_once`], and the
    /// implementation **must** use it to forgive a `Spent` reading — and
    /// forgive it *only* then. See that field's docs.
    fn grant_is_live(&self, grant: GrantId, spent_by_this_ticket: bool) -> bool;

    /// Is this realm still the same live realm the ask was admitted against?
    ///
    /// Not merely "does a realm with this id exist": a declared realm keeps
    /// its id across a process death.
    fn realm_is_the_same(&self, realm: &RealmId) -> bool;
}

/// The outstanding-obligation table.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    open: BTreeMap<DesignationId, DesignationTicket>,
    /// Principals whose last ask raised no card, and until when their next one
    /// is answered [`OpenRefusal::Busy`]. See [`Self::hold`].
    held: Vec<(PrincipalIdentity, Instant)>,
    /// Principals whose pickers the human turned down, on the consent cards'
    /// schedule ([`COOL_DOWN_FIRST`](crate::petitions::COOL_DOWN_FIRST)): a
    /// picker seizes the keyboard as a consent card does, so an agent told no
    /// may not put the next one up at once.
    refused: CoolDowns,
    next: u32,
    policy: TimeoutPolicy,
}

impl Ledger {
    pub(crate) fn new(policy: TimeoutPolicy) -> Self {
        Self {
            open: BTreeMap::new(),
            held: Vec::new(),
            refused: CoolDowns::default(),
            next: 1,
            policy,
        }
    }

    /// **Keep this principal's slot taken for [`UNRAISED_HOLD`]**, because its
    /// ask ended before any card was on screen (GHSA-qjrr-fvr4-g8hc).
    ///
    /// The one-card rule paces asks by the human's answer. An ask that fails
    /// on the way to the screen has no such pace, and each one reads a
    /// directory on the event loop.
    pub(crate) fn hold(&mut self, principal: &PrincipalIdentity, now: Instant) {
        self.held.retain(|(who, _)| who != principal);
        self.held.push((principal.clone(), now + UNRAISED_HOLD));
    }

    /// `id`'s picker is on screen. From here on, ending without a file counts
    /// as a refusal.
    pub(crate) fn mark_shown(&mut self, id: DesignationId) {
        if let Some(ticket) = self.open.get_mut(&id) {
            ticket.shown = true;
        }
    }

    /// The human dismissed this principal's picker.
    pub(crate) fn dismissed(&mut self, principal: &PrincipalIdentity, now: Instant) {
        self.refused.refused(principal, now);
    }

    /// The human chose a file for this principal: its count starts over.
    pub(crate) fn chosen(&mut self, principal: &PrincipalIdentity) {
        self.refused.accepted(principal);
    }

    pub(crate) fn timeout_policy(&self) -> TimeoutPolicy {
        self.policy
    }

    /// **The one mint.**
    ///
    /// Refuses [`OpenRefusal::Busy`] when this principal already owes a
    /// terminal, is [held](Self::hold), or had its last pickers refused, and
    /// [`OpenRefusal::Full`] at the resource bound.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        &mut self,
        connection: ConnectionId,
        facet_id: u32,
        grant_wire_id: u32,
        grant: GrantId,
        principal: &PrincipalIdentity,
        realm: &RealmId,
        ask: AskedFor,
        spent_once: bool,
        deadline: Instant,
        now: Instant,
    ) -> Result<DesignationId, OpenRefusal> {
        self.held.retain(|(_, until)| now < *until);
        if self.owes(principal)
            || self.held.iter().any(|(who, _)| who == principal)
            || self.refused.cooling(principal, now)
        {
            return Err(OpenRefusal::Busy);
        }
        if self.open.len() >= MAX_OUTSTANDING {
            return Err(OpenRefusal::Full);
        }
        let id = DesignationId(self.next);
        // Saturating rather than wrapping: ids are never reused, and a core
        // that somehow minted four billion designations should stop minting
        // rather than start reusing. `open` then refuses `Full` forever,
        // which is fail-closed.
        self.next = self.next.saturating_add(1);
        self.open.insert(
            id,
            DesignationTicket {
                id,
                connection,
                facet_id,
                grant_wire_id,
                grant,
                principal: principal.clone(),
                realm: realm.clone(),
                ask,
                spent_once,
                deadline,
                shown: false,
            },
        );
        Ok(id)
    }

    /// Whether `id` still names an outstanding obligation.
    ///
    /// A read, never a spend: the picker round asks it every turn to find a
    /// card whose obligation has left the ledger under it (a sweep expired
    /// it, a teardown withdrew it, a realm death forgot it), and a query that
    /// removed the ticket would answer the question by destroying it.
    pub(crate) fn is_open(&self, id: DesignationId) -> bool {
        self.open.contains_key(&id)
    }

    /// Read one outstanding ticket without spending it.
    ///
    /// Exists for exactly one caller — the raise, which needs the ask and the
    /// deadline to build a picker and to copy the grab's backstop from. It
    /// hands out a **shared** reference, so nothing reached through it can
    /// become a redemption: [`Redeemed`] is produced only by [`Self::redeem`],
    /// which consumes the ticket by value.
    pub(crate) fn peek(&self, id: DesignationId) -> Option<&DesignationTicket> {
        self.open.get(&id)
    }

    /// The oldest outstanding obligation, by id.
    ///
    /// Ascending id is minting order, so this is first-asked-first-shown:
    /// the queue discipline the petition registry's `front_pending` already
    /// uses, for the same reason (a human should meet asks in the order they
    /// were made, not in whatever order a map iterates).
    pub(crate) fn front_open(&self) -> Option<DesignationId> {
        self.open.keys().next().copied()
    }

    /// Whether this principal is already owed a terminal: what refuses it a
    /// second ask, and what holds its actuation and layout uses
    /// `consent_held` (`enforcement`, step 5b).
    pub(crate) fn owes(&self, principal: &PrincipalIdentity) -> bool {
        self.open.values().any(|t| &t.principal == principal)
    }

    pub(crate) fn outstanding(&self) -> usize {
        self.open.len()
    }

    /// **The one spend.**
    ///
    /// Removes the ticket and hands it over by value. A second call with the
    /// same id returns `None` — and because the ticket is neither `Copy` nor
    /// `Clone`, a caller cannot keep a spare either. This, not a flag, is what
    /// makes a double redemption unreachable.
    pub(crate) fn take(&mut self, id: DesignationId) -> Option<DesignationTicket> {
        self.open.remove(&id)
    }

    /// Take a ticket and judge it against the world.
    ///
    /// **The ticket is consumed either way.** An obligation answered `Err` is
    /// still answered: the client is owed exactly one terminal, and a refusal
    /// is one. Leaving it in the ledger so it could be retried would be an
    /// obligation that outlives its own answer.
    ///
    /// # The caller owes a journal line before it owes a send
    ///
    /// This removes the obligation and hands back either a judgement or the
    /// ticket, and **the caller must record the outcome before it attempts to
    /// send anything.** The reason is a real hazard rather than tidiness:
    /// `Outbox::send` refuses at its frame cap without queueing, and
    /// `send_or_queue` refuses at its byte and fd caps, so a send can fail
    /// after the obligation is already gone. A caller that recorded only on
    /// success would leave a journal showing an `owed` decision that never
    /// closes, against a rung that was spent and a descriptor that was
    /// dropped.
    ///
    /// The petition path solved this shape already: `deliver_resolution`
    /// "refuses it typed and records `PetitionUndelivered` itself, from the
    /// one funnel that covers every refusal reason". Whoever writes the
    /// redemption caller (P2.6.6) owes the same funnel, and
    /// [`Redeemed`]'s `#[must_use]` is only half a reminder — it catches a
    /// dropped judgement, not an unrecorded send failure.
    pub(crate) fn redeem(
        &mut self,
        id: DesignationId,
        world: &dyn Liveness,
        now: Instant,
    ) -> Result<Redeemed, (Option<DesignationTicket>, Undelivered)> {
        let Some(ticket) = self.open.remove(&id) else {
            // Nothing owed under this id: already redeemed, expired, or the
            // connection was withdrawn. Not an error the caller can act on,
            // and deliberately not distinguished from a forged id -- ids are
            // never reused, so both mean "this names nothing".
            return Err((None, Undelivered::TimedOut));
        };
        if now >= ticket.deadline {
            return Err((Some(ticket), Undelivered::TimedOut));
        }
        // Grant first, then realm: the grant is the authority question and the
        // realm is the destination question, and a reader should see the
        // authority answered first.
        if !world.grant_is_live(ticket.grant, ticket.spent_once) {
            return Err((Some(ticket), Undelivered::AuthorityDied));
        }
        if !world.realm_is_the_same(&ticket.realm) {
            return Err((Some(ticket), Undelivered::RealmDied));
        }
        Ok(Redeemed { ticket })
    }

    /// Tickets whose deadline has passed, removed. Ascending by id. One whose
    /// picker was up counts as refused; one that waited its whole life in the
    /// queue cost the human nothing.
    pub(crate) fn expire_due(&mut self, now: Instant) -> Vec<DesignationTicket> {
        let due: Vec<DesignationId> = self
            .open
            .iter()
            .filter(|(_, t)| now >= t.deadline)
            .map(|(id, _)| *id)
            .collect();
        let due: Vec<_> = due
            .into_iter()
            .filter_map(|id| self.open.remove(&id))
            .collect();
        self.count_shown(&due, now);
        due
    }

    /// Every ticket of one connection, removed.
    ///
    /// The teardown path: a peer that disconnects is owed nothing, and an
    /// obligation naming a connection that is gone must not outlive it. A
    /// picker taken off the screen this way counts as refused, or leaving just
    /// before the human answers would be a way never to be told no.
    pub(crate) fn withdraw_connection(
        &mut self,
        connection: ConnectionId,
        now: Instant,
    ) -> Vec<DesignationTicket> {
        let theirs: Vec<DesignationId> = self
            .open
            .iter()
            .filter(|(_, t)| t.connection == connection)
            .map(|(id, _)| *id)
            .collect();
        let theirs: Vec<_> = theirs
            .into_iter()
            .filter_map(|id| self.open.remove(&id))
            .collect();
        self.count_shown(&theirs, now);
        theirs
    }

    fn count_shown(&mut self, ended: &[DesignationTicket], now: Instant) {
        for ticket in ended.iter().filter(|t| t.shown) {
            self.refused.refused(&ticket.principal, now);
        }
    }

    /// Every ticket naming one realm, removed.
    ///
    /// Called when a realm dies, on `clipboard_slot.forget_realm`'s precedent
    /// three lines away in `session::close_realm`: an outstanding designation
    /// addressed to a realm that has died is abandoned rather than left to be
    /// redeemed against whatever next holds that id.
    pub(crate) fn forget_realm(&mut self, realm: &RealmId) -> Vec<DesignationTicket> {
        let theirs: Vec<DesignationId> = self
            .open
            .iter()
            .filter(|(_, t)| &t.realm == realm)
            .map(|(id, _)| *id)
            .collect();
        theirs
            .into_iter()
            .filter_map(|id| self.open.remove(&id))
            .collect()
    }

    /// Whether a file ask that `grant` admitted is still waiting for a human.
    pub(crate) fn owes_under(&self, grant: GrantId) -> bool {
        self.open.values().any(|ticket| ticket.grant == grant)
    }

    /// Every ticket one grant admitted, removed.
    ///
    /// Called when the human revokes that grant on the grants panel (issue
    /// #194): the picker's question is about a grant that is gone, so the card
    /// must not still be able to go up and be confirmed.
    pub(crate) fn forget_grant(&mut self, grant: GrantId) -> Vec<DesignationTicket> {
        let theirs: Vec<DesignationId> = self
            .open
            .iter()
            .filter(|(_, t)| t.grant == grant)
            .map(|(id, _)| *id)
            .collect();
        theirs
            .into_iter()
            .filter_map(|id| self.open.remove(&id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENT_A: &str = "vitrin://local/principal/agent-a";
    const IDENT_B: &str = "vitrin://local/principal/agent-b";

    fn ident(s: &str) -> PrincipalIdentity {
        PrincipalIdentity::parse(s).expect("fixture identity parses")
    }

    fn grant(raw: u64) -> GrantId {
        GrantId::from_u64_for_test(raw)
    }

    /// A world where everything is alive. Tests narrow it per case, so a test
    /// that means "the grant died" says only that.
    struct World {
        dead_grants: Vec<GrantId>,
        /// Grants whose row reads `Spent`. Forgiven only for the ticket that
        /// spent it, which is the whole point of the `spent_by_this_ticket`
        /// parameter.
        spent_grants: Vec<GrantId>,
        gone_realms: Vec<RealmId>,
    }

    impl World {
        fn alive() -> Self {
            Self {
                dead_grants: Vec::new(),
                spent_grants: Vec::new(),
                gone_realms: Vec::new(),
            }
        }
    }

    impl Liveness for World {
        fn grant_is_live(&self, grant: GrantId, spent_by_this_ticket: bool) -> bool {
            if self.dead_grants.contains(&grant) {
                return false;
            }
            if self.spent_grants.contains(&grant) {
                // The production rule, in miniature: a `Spent` row is
                // forgiven exactly when THIS ticket is what spent it.
                return spent_by_this_ticket;
            }
            true
        }

        fn realm_is_the_same(&self, realm: &RealmId) -> bool {
            !self.gone_realms.contains(realm)
        }
    }

    struct Fixture {
        ledger: Ledger,
        connection: ConnectionId,
        now: Instant,
    }

    impl Fixture {
        fn new() -> Self {
            let mut registry = crate::petitions::PetitionRegistry::new(
                crate::petitions::ConsentPolicy::Interactive,
                crate::petitions::PetitionConfig::default(),
            );
            Self {
                ledger: Ledger::new(TimeoutPolicy::default()),
                connection: registry.register_connection(),
                now: Instant::now(),
            }
        }

        fn open_for(
            &mut self,
            who: &str,
            row: u64,
            realm: &str,
            spent_once: bool,
        ) -> DesignationId {
            self.ledger
                .open(
                    self.connection,
                    7,
                    9,
                    grant(row),
                    &ident(who),
                    &RealmId::new(realm),
                    AskedFor::File { write: false },
                    spent_once,
                    self.now + Duration::from_secs(30),
                    self.now,
                )
                .expect("the fixture ledger admits this ask")
        }
    }

    impl Fixture {
        fn ask(&mut self, who: &str, now: Instant) -> Result<DesignationId, OpenRefusal> {
            self.ledger.open(
                self.connection,
                7,
                9,
                grant(1),
                &ident(who),
                &RealmId::new("realm-0"),
                AskedFor::Dir,
                false,
                now + Duration::from_secs(30),
                now,
            )
        }
    }

    /// An ask that raised no card keeps its principal's slot for a moment, and
    /// nobody else's (GHSA-qjrr-fvr4-g8hc).
    #[test]
    fn an_ask_that_raised_no_card_is_not_followed_at_once() {
        let mut f = Fixture::new();
        let id = f.open_for(IDENT_A, 1, "realm-0", false);
        f.ledger.hold(&ident(IDENT_A), f.now);
        assert!(f.ledger.take(id).is_some());
        let now = f.now;
        let almost = now + UNRAISED_HOLD - Duration::from_millis(1);
        assert_eq!(f.ask(IDENT_A, almost), Err(OpenRefusal::Busy));
        assert!(f.ask(IDENT_B, almost).is_ok());
        assert!(f.ask(IDENT_A, now + UNRAISED_HOLD).is_ok());
    }

    /// A picker the human turned down is not followed by another at once, and
    /// each further one waits twice as long, as a consent card does. Turned
    /// down is dismissed, left until it timed out, or taken away by a
    /// disconnect; an ask nobody saw is not, and a chosen file starts it over.
    #[test]
    fn a_refused_picker_costs_its_principal_a_growing_wait() {
        type End = fn(&mut Fixture, DesignationId, Instant);
        let dismiss: End = |f, id, now| {
            assert!(f.ledger.take(id).is_some());
            f.ledger.dismissed(&ident(IDENT_A), now);
        };
        let time_out: End = |f, _, now| {
            let late = now + Duration::from_secs(30);
            assert_eq!(f.ledger.expire_due(late).len(), 1);
        };
        let disconnect: End = |f, _, now| {
            assert_eq!(f.ledger.withdraw_connection(f.connection, now).len(), 1);
        };
        let first = crate::petitions::COOL_DOWN_FIRST;
        for (end, ends_after) in [
            (dismiss, Duration::ZERO),
            (time_out, Duration::from_secs(30)),
            (disconnect, Duration::ZERO),
        ] {
            let mut f = Fixture::new();
            for wait in [Duration::ZERO, first, 2 * first] {
                let id = f.open_for(IDENT_A, 1, "realm-0", false);
                f.ledger.mark_shown(id);
                let now = f.now;
                end(&mut f, id, now);
                f.now += ends_after;
                if !wait.is_zero() {
                    let almost = f.now + wait - Duration::from_millis(1);
                    assert_eq!(f.ask(IDENT_A, almost), Err(OpenRefusal::Busy), "{wait:?}");
                }
                f.now += wait;
            }
            // Nobody else waits.
            f.now -= first;
            let other = f.open_for(IDENT_B, 2, "realm-0", false);
            assert!(f.ledger.take(other).is_some());
            f.now += first;

            // A chosen file starts the count over.
            f.ledger.chosen(&ident(IDENT_A));
            let id = f.open_for(IDENT_A, 1, "realm-0", false);
            f.ledger.mark_shown(id);
            let now = f.now;
            end(&mut f, id, now);
            f.now += ends_after;
            f.open_for(IDENT_A, 1, "realm-0", false);
        }

        // An ask that timed out in the queue was never refused.
        let mut f = Fixture::new();
        for _ in 0..3 {
            f.open_for(IDENT_A, 1, "realm-0", false);
            f.now += Duration::from_secs(30);
            assert_eq!(f.ledger.expire_due(f.now).len(), 1);
        }
        f.open_for(IDENT_A, 1, "realm-0", false);
    }

    /// **One terminal per ask, and a second redemption is unreachable.**
    ///
    /// The type carries most of this — `DesignationTicket` is neither `Copy`
    /// nor `Clone` and `redeem` consumes what `take` removed — so what is left
    /// to check at runtime is that the ledger really forgets. If this ever
    /// returns a second `Ok`, the client receives two terminals for one ask,
    /// which the IDL forbids and which for a designation means two
    /// descriptors from one approval.
    #[test]
    fn a_designation_can_be_redeemed_exactly_once() {
        let mut f = Fixture::new();
        let id = f.open_for(IDENT_A, 1, "realm-0", false);
        let world = World::alive();

        assert!(
            f.ledger.redeem(id, &world, f.now).is_ok(),
            "the first redemption must deliver"
        );
        let (ticket, why) = f
            .ledger
            .redeem(id, &world, f.now)
            .expect_err("a second redemption of one designation must not deliver");
        assert!(ticket.is_none(), "there is no ticket left to return");
        assert_eq!(why, Undelivered::TimedOut);
        assert_eq!(f.ledger.outstanding(), 0);
    }

    /// **A revoked grant delivers nothing.** The case this module is shaped
    /// around: a descriptor is authority the core cannot recall, so the answer
    /// is re-derived at the instant of delivery rather than trusted from
    /// admission.
    #[test]
    fn a_grant_that_died_while_the_human_browsed_delivers_nothing() {
        let mut f = Fixture::new();
        let id = f.open_for(IDENT_A, 1, "realm-0", false);
        let world = World {
            dead_grants: vec![grant(1)],
            ..World::alive()
        };
        let (ticket, why) = f
            .ledger
            .redeem(id, &world, f.now)
            .expect_err("a revoked grant must not deliver a descriptor");
        assert_eq!(why, Undelivered::AuthorityDied);
        assert!(
            ticket.is_some(),
            "the caller needs the ticket to voice the refusal to the right facet"
        );
        assert_eq!(
            f.ledger.outstanding(),
            0,
            "a refused obligation is still an answered one and must leave the ledger"
        );
    }

    /// **A `once` rung is forgiven only for the ticket that spent it.**
    ///
    /// `commit_use` marks a `once` row `Spent` at admission and `refusal_for`
    /// reports `Spent` as `Expired`, so a naive re-ask would refuse every
    /// single-use designation, always. The forgiveness that fixes it must be
    /// narrow: this test is the difference between a query that is correct and
    /// one that is correct-for-now.
    #[test]
    fn a_spent_row_is_forgiven_for_its_own_ticket_and_for_no_other() {
        let world = World {
            spent_grants: vec![grant(1)],
            ..World::alive()
        };

        // The ticket that spent it: delivered.
        let mut f = Fixture::new();
        let mine = f.open_for(IDENT_A, 1, "realm-0", true);
        assert!(
            f.ledger.redeem(mine, &world, f.now).is_ok(),
            "the ticket whose own admission spent the rung must still deliver, or no \
             single-use designation could ever be delivered at all"
        );

        // A ticket on the same row that did NOT spend it: refused.
        let mut f = Fixture::new();
        let theirs = f.open_for(IDENT_A, 1, "realm-0", false);
        let (_, why) = f
            .ledger
            .redeem(theirs, &world, f.now)
            .expect_err("a spent row must not be forgiven for a ticket that did not spend it");
        assert_eq!(why, Undelivered::AuthorityDied);
    }

    /// **A realm that died between the ask and the answer delivers nothing.**
    ///
    /// The hole none of this issue's candidate designs caught.
    /// `session::close_realm` touches no grant row, so a liveness query alone
    /// answers `Live` for a grant over a realm that is gone — and a *declared*
    /// realm keeps its id across a process death, so the id can name a new
    /// process after a relaunch. Without this check the human's editor crashes
    /// mid-pick, they restart it, they confirm, and the descriptor lands in a
    /// process they never approved.
    #[test]
    fn a_realm_that_died_between_the_ask_and_the_answer_delivers_nothing() {
        let mut f = Fixture::new();
        let id = f.open_for(IDENT_A, 1, "realm-0", false);
        let world = World {
            gone_realms: vec![RealmId::new("realm-0")],
            ..World::alive()
        };
        let (_, why) = f
            .ledger
            .redeem(id, &world, f.now)
            .expect_err("a designation must not be delivered into a realm that has died");
        assert_eq!(why, Undelivered::RealmDied);
    }

    /// The deadline is checked before authority, so an obligation nobody
    /// answered reads as `TimedOut` rather than as something about the grant.
    #[test]
    fn an_obligation_past_its_deadline_delivers_nothing() {
        let mut f = Fixture::new();
        let id = f.open_for(IDENT_A, 1, "realm-0", false);
        let (ticket, why) = f
            .ledger
            .redeem(id, &World::alive(), f.now + Duration::from_secs(31))
            .expect_err("an obligation past its deadline must not deliver");
        assert_eq!(why, Undelivered::TimedOut);
        assert!(ticket.is_some());
    }

    /// **One card at a time per principal** — the IDL's `refusal.busy`. Two
    /// stacked in front of one human is the consent-fatigue shape.
    #[test]
    fn one_principal_owes_at_most_one_terminal() {
        let mut f = Fixture::new();
        f.open_for(IDENT_A, 1, "realm-0", false);
        let again = f.ledger.open(
            f.connection,
            7,
            9,
            grant(2),
            &ident(IDENT_A),
            &RealmId::new("realm-0"),
            AskedFor::Dir,
            false,
            f.now + Duration::from_secs(30),
            f.now,
        );
        assert_eq!(again, Err(OpenRefusal::Busy));

        // A different principal is unaffected: `busy` is per principal, not a
        // session-wide lock.
        let other = f.ledger.open(
            f.connection,
            7,
            9,
            grant(3),
            &ident(IDENT_B),
            &RealmId::new("realm-0"),
            AskedFor::Dir,
            false,
            f.now + Duration::from_secs(30),
            f.now,
        );
        assert!(other.is_ok(), "busy is per principal, not per session");
    }

    /// The ledger cannot be grown without bound by peers who ask and never
    /// answer.
    #[test]
    fn the_ledger_has_a_resource_bound() {
        let mut f = Fixture::new();
        for i in 0..MAX_OUTSTANDING {
            let who = format!("vitrin://local/principal/agent-{i}");
            f.ledger
                .open(
                    f.connection,
                    7,
                    9,
                    grant(i as u64),
                    &ident(&who),
                    &RealmId::new("realm-0"),
                    AskedFor::Dir,
                    false,
                    f.now + Duration::from_secs(30),
                    f.now,
                )
                .expect("under the bound");
        }
        let over = f.ledger.open(
            f.connection,
            7,
            9,
            grant(99),
            &ident("vitrin://local/principal/agent-over"),
            &RealmId::new("realm-0"),
            AskedFor::Dir,
            false,
            f.now + Duration::from_secs(30),
            f.now,
        );
        assert_eq!(over, Err(OpenRefusal::Full));
    }

    /// Ids are never reused, so a stale id names nothing rather than naming
    /// something new. The teardown paths take tickets out; the counter does
    /// not go back.
    #[test]
    fn ids_are_never_reused() {
        let mut f = Fixture::new();
        let first = f.open_for(IDENT_A, 1, "realm-0", false);
        assert_eq!(f.ledger.withdraw_connection(f.connection, f.now).len(), 1);
        let second = f.open_for(IDENT_A, 1, "realm-0", false);
        assert_ne!(
            first, second,
            "a reused id would let a stale redemption name a live obligation"
        );
    }

    /// Teardown: an obligation must not outlive the connection that asked, or
    /// the realm it addresses.
    #[test]
    fn teardown_takes_obligations_with_it() {
        let mut f = Fixture::new();
        f.open_for(IDENT_A, 1, "realm-0", false);
        f.open_for(IDENT_B, 2, "realm-1", false);
        assert_eq!(f.ledger.outstanding(), 2);

        // The realm's precedent is `clipboard_slot.forget_realm`, three lines
        // away in `session::close_realm`.
        let forgotten = f.ledger.forget_realm(&RealmId::new("realm-0"));
        assert_eq!(forgotten.len(), 1);
        assert_eq!(forgotten[0].realm().as_str(), "realm-0");
        assert_eq!(f.ledger.outstanding(), 1);

        assert_eq!(f.ledger.withdraw_connection(f.connection, f.now).len(), 1);
        assert_eq!(f.ledger.outstanding(), 0);
    }

    /// Revoking one grant ends the asks *it* admitted and nobody else's
    /// (issue #194), in the same realm as well as another.
    #[test]
    fn a_revoked_grant_takes_only_its_own_obligations() {
        let mut f = Fixture::new();
        let theirs = f.open_for(IDENT_A, 1, "realm-0", false);
        let other = f.open_for(IDENT_B, 2, "realm-0", false);
        let gone: Vec<_> = f
            .ledger
            .forget_grant(grant(1))
            .iter()
            .map(|t| t.id())
            .collect();
        assert_eq!(gone, [theirs]);
        assert!(!f.ledger.is_open(theirs));
        assert!(f.ledger.is_open(other));
        assert!(f.ledger.forget_grant(grant(1)).is_empty());
    }

    /// The sweep removes what is due and leaves what is not.
    #[test]
    fn expiry_removes_only_what_is_due() {
        let mut f = Fixture::new();
        let soon = f
            .ledger
            .open(
                f.connection,
                7,
                9,
                grant(1),
                &ident(IDENT_A),
                &RealmId::new("realm-0"),
                AskedFor::Dir,
                false,
                f.now + Duration::from_secs(5),
                f.now,
            )
            .expect("admitted");
        f.ledger
            .open(
                f.connection,
                7,
                9,
                grant(2),
                &ident(IDENT_B),
                &RealmId::new("realm-0"),
                AskedFor::Dir,
                false,
                f.now + Duration::from_secs(60),
                f.now,
            )
            .expect("admitted");

        let due = f.ledger.expire_due(f.now + Duration::from_secs(10));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id(), soon);
        assert_eq!(f.ledger.outstanding(), 1);
    }

    /// The timeout policy is carried, defaults to the fail-closed reading, and
    /// is the owner's to set.
    #[test]
    fn the_timeout_policy_defaults_to_spending() {
        assert_eq!(TimeoutPolicy::default(), TimeoutPolicy::Spends);
        assert_eq!(
            Ledger::new(TimeoutPolicy::default()).timeout_policy(),
            TimeoutPolicy::Spends
        );
        assert_eq!(
            Ledger::new(TimeoutPolicy::Restores).timeout_policy(),
            TimeoutPolicy::Restores
        );
    }
}
