// SPDX-License-Identifier: MPL-2.0
//! The grant request flow (P1.4.3, issue #27): the petition lifecycle state
//! machine of the capability kernel -- `request_grant` to pending entry, the
//! consent-policy seam, and resolution toward an active [`GrantTable`] row
//! (minted at delivery, on the petitioner's connection -- see below).
//!
//! [`PetitionRegistry`] owns every **pending** petition in the core, across
//! all principal connections, because the IDL's admission policy crosses
//! connections: "pending-petition admission is capped per verified identity,
//! across all of that identity's connections", plus a global ceiling on
//! concurrent-plus-queued prompts. The per-connection halves of the flow --
//! wire decode, the multi-`new_id` rule, the petition-rate ceiling, the
//! live-object cap, and event emission -- live in
//! [`crate::principal::PrincipalServer`], which is also the **single
//! emission path** for petition-lifecycle events: every resolution, whether
//! decided here at admission or later (scripted injector, timeout), is
//! delivered through `PrincipalServer::deliver_resolution`, whose
//! pending-to-resolved flip enforces the IDL's "resolved fires exactly once
//! ever" as a state transition, not a convention -- and which mints the
//! grant-table row of a granted verdict at that same instant (see the
//! delivery decision below). On the registry side the
//! same invariant holds by construction: resolving **removes** the pending
//! entry, so a petition cannot resolve twice any more than a moved value
//! can be moved twice.
//!
//! # Decisions this task settles
//!
//! **Consent timeout: 120 seconds, configurable
//! ([`PetitionConfig::consent_timeout`]).** Two minutes matches the
//! elevation-prompt convention (Windows UAC and sudo-style askpass prompts
//! time out on the order of one to two minutes): long enough for a human to
//! actually read a first-contact consent prompt -- the prompt is the
//! security surface, and a rushed prompt breeds reflexive clicking -- and
//! short enough that an abandoned prompt does not pin the identity's
//! admission slot (and, once E7 renders prompts, the physical-input grab)
//! indefinitely. The deadline is half-open and fail-closed exactly like
//! grant expiry in [`crate::grants`]: a petition still pending at
//! `admitted_at + timeout` (`now >= deadline`) resolves `timed_out`.
//!
//! **Duplicate concurrent petitions do not coalesce; the valve is the
//! admission cap resolving `busy`.** The IDL prescribes the mechanism
//! verbatim ("excess petitions resolve busy") and coalescing would break
//! two of its invariants: each petition mints its own five wire objects and
//! owes its own exactly-once `resolved` terminal, so folding two petitions
//! onto one decision would either double-fire one `resolved` or leave one
//! petition unresolved -- a hang, which denial explicitly must never be.
//! Nor are two look-alike petitions semantically one: the human may
//! legitimately approve the first and deny a second asked minutes later.
//! Caps: **4 pending per verified identity** (a compliant Phase-1 agent has
//! at most one in flight; 4 tolerates a re-petition racing a timeout
//! without letting one credential queue a prompt storm) and **16 pending
//! globally** (more prompts than a human can meaningfully answer is
//! consent fatigue by definition). Both configurable
//! ([`PetitionConfig`]); both refusals are `busy`, the IDL's one
//! consent-fatigue outcome.
//!
//! **A refused card is remembered** (GHSA-grcc-x9f6-j95q). The caps bound how
//! many petitions wait, not how many cards follow one another. So after a
//! second denial, timeout on screen or disconnect under a card in a row, that
//! identity's new petitions resolve `busy` and its queued ones are passed over,
//! for a time that doubles with each further one ([`COOL_DOWN_FIRST`]).
//!
//! **Server default event-rate ceiling: 20 events/second.** The wire's
//! `max_event_rate = 0` means "the server's default ceiling -- never
//! unlimited"; 20/s is the PRD's own example grant constraint (Doc 2
//! section 5.2 usage example) and rows never state "unlimited"
//! ([`crate::grants::Constraints::max_event_rate`] is non-zero by type).
//! A petition that asks for more than [`MAX_EVENT_RATE`] gets that, and the
//! card shows the ceiling it will really have.
//! The default is resolved to a concrete ceiling **at admission**, so a
//! pending petition already carries the effective rate its row will state.
//!
//! **Auto-approve grants exactly what was petitioned.** Under
//! [`ConsentPolicy::AutoApprove`] (the walking skeleton and headless CI;
//! plan risk R6) the effective authority equals the requested authority
//! with wire defaults resolved (`expiry_ms = 0` to no time bound,
//! `max_event_rate = 0` to the default ceiling, and the ceiling's own bound
//! applied). Narrowing is what the
//! consent surface is *for*; a policy that has no human has nobody to
//! choose a narrower shape on the human's behalf. Every auto-approval is
//! loudly logged (`tracing::warn!`) per approval, on top of the startup
//! warning the `--consent=auto-approve` flag emits.
//!
//! **A granted decision becomes a grant-table row only at delivery.**
//! Every consent path (auto-approve, scripted, and E7's human approval
//! when it lands) produces an [`ApprovedGrant`] -- the effective authority
//! plus everything the row states -- and the row is inserted by
//! `PrincipalServer::deliver_resolution`, in the same single-threaded step
//! that flips the wire grant handle and emits `resolved(granted)`.
//! Decision-time insertion would open a window (decision made, delivery
//! not yet run) in which the table holds an active row the connection's
//! teardown cannot see: teardown removes rows by scanning *resolved*
//! grant handles, and a handle flips only at delivery, so a connection
//! dying inside that window would orphan live authority -- violating the
//! IDL's "all of the principal's grants die with the connection"
//! (`vitrin_principal`). Minting at delivery closes the window by
//! construction: authority exists if and only if its wire handle
//! resolved, the teardown scan is complete, and an approval whose
//! petitioner disconnected while the decision was in flight evaporates
//! without ever creating a row. The wire cannot tell the difference:
//! "granted" is announced by `resolved`, and any facet use before that
//! refuses `not_granted` at the chokepoint either way.
//!
//! **An `egress` petition for a name waits for the name** (P2.7.4, issue #198).
//! What the human approves, and what the row then holds, is the addresses the
//! host led to when they were asked. So such a petition pends under every
//! policy until the egress proxy has looked its host up, or every host of the
//! template it names
//! ([`PetitionRegistry::to_look_up`], [`PetitionRegistry::looked_up`]): it is
//! passed over by the prompt queue, no approval of it is accepted, and under
//! auto-approve, where nothing else would have made it wait, it resolves the
//! moment the answer comes. It takes an admission slot meanwhile, like any
//! petition that waits. A host with no address resolves it `unavailable`: what
//! it names is not there. For a template that is any one of its hosts, because
//! the alternative is a grant that is not the list the operator wrote. This
//! process looks nothing up itself, and a host written as an address leads to
//! that address and waits for nothing.
//!
//! **Interactive policy pends for a human decision.**
//! [`ConsentPolicy::Interactive`] admits the petition into the pending
//! table and emits `vitrin_consent.state(queued)` -- "waiting behind ... a
//! policy decision" -- and it leaves the table by exactly one of three
//! doors: [`PetitionRegistry::resolve_human`] (P1.7.2's consent prompt, the
//! production path), [`PetitionRegistry::expire_due`] (the consent
//! timeout), or [`PetitionRegistry::withdraw_connection`] (the petitioner
//! disconnected). Fail-closed by construction in every direction: a
//! petition nobody answers resolves `timed_out`, and nothing but an
//! affirmative human decision produces a grant.
//!
//! The embedder that raises those prompts is now wired (issue #90):
//! [`crate::session::service_consent_round`] runs once per dispatch round on
//! the nested backend, raising the front pending petition through
//! [`crate::consent::grab::ConsentGrab::raise`] and routing a human's click
//! into [`PetitionRegistry::resolve_human`]. Under `interactive` a petition a
//! human never answers still resolves `timed_out` -- fail-closed -- but that
//! is now the fallback rather than the only outcome. (`--headless` has no
//! display and no physical input device, so it is refused with
//! `--consent=interactive` at startup; auto-approve is the headless policy.)
//!
//! **The scripted-consent injector is a build-gated hook, not a policy and
//! not a wire message.** The IDL is explicit that consent decisions are not
//! protocol-expressible; tests approve/deny/narrow specific pending
//! petitions through [`PetitionRegistry::resolve_scripted`], compiled only
//! under `cfg(test)` or the `scripted-consent` cargo feature. A deployment
//! build cannot even name the symbol. Scripted approval may **narrow** the
//! requested authority (fewer verbs, a shorter rung, a tighter expiry) --
//! exactly what `resolved`'s effective arguments exist to carry -- and a
//! decision that would *widen* it is refused typed, fail-closed, with the
//! petition left pending.
//!
//! **Timeout driving: injected time, embedder-polled.** Like
//! [`crate::grants`], this module never reads a clock; every operation
//! takes `now`, and expiry is a poll rather than a self-driven alarm:
//! [`PetitionRegistry::expire_due`] returns the resolutions whose deadline
//! passed and the embedder -- the runtime's armed calloop timer,
//! `session::sweep` -- routes each to its connection's
//! `deliver_resolution`. The timer needs no
//! precision guarantee: a late poll only stretches a prompt's life, never
//! resurrects a resolved petition.
//!
//! **Withdrawal on disconnect.** A pending petition is withdrawn when its
//! connection closes ("consent is in-context, so the prompt disappears with
//! the petitioner"): connection teardown calls
//! [`PetitionRegistry::withdraw_connection`], dropping every pending entry
//! of that connection with no events (the connection that could carry them
//! is gone; `resolved` then never fires for those petitions, which is the
//! documented withdrawal semantics, not a violated exactly-once). The
//! same teardown removes the connection's granted rows from the
//! [`GrantTable`] -- see `PrincipalServer::teardown`, which owns the
//! whole contract. A resolution already produced but not yet delivered
//! when the connection dies is phase-refused at delivery and dropped
//! whole -- safe, because its row was never minted (previous paragraph).
//!
//! **The `consent_held` mapping (P1.4.4, issue #28), absent a renderer.**
//! The IDL keys the chokepoint's `consent_held` refusal on "the
//! principal's own pending petition **has a prompt up**" -- prompt states
//! are `queued`, `shown`, `closed`, and "up" is exactly **`shown`**
//! ("visible; physical input is grabbed by the prompt"): the hold exists
//! because the human is *actively deciding about this principal*, which a
//! merely `queued` petition -- waiting behind another prompt or a policy
//! decision, nothing on screen, no input grab -- does not entail. So the
//! registry tracks a per-petition `prompt_shown` flag: E7's renderer
//! (P1.7.2) calls [`PetitionRegistry::mark_prompt_shown`] when it
//! composites the prompt (the same moment it emits
//! `vitrin_consent.state(shown)` through the connection's emission path),
//! and the prompt is *down* when the petition leaves the pending table
//! (resolution or withdrawal -- the moments that emit/imply `closed`) **or
//! when the prompt is taken off screen with the petition still pending**,
//! which is [`PetitionRegistry::mark_prompt_hidden`].
//!
//! That second clearing path was missing when P1.7.2 first landed, and its
//! absence was a live defect rather than a tidiness one: the only way to
//! advance a prompt queue is `lower` then `raise`
//! ([`crate::consent::grab::ConsentGrab`]), and with no way to clear the
//! flag the *lowered* petition stayed marked `shown` while a different
//! petition's card was on screen. `prompt_up_for` then kept answering
//! `true` for the first principal, so the chokepoint refused its
//! actuations `consent_held` -- citing a prompt no human could see -- for
//! up to the full [`PetitionConfig::consent_timeout`]. Fail-closed, so
//! never an authority leak, but a silent two-minute denial of authority the
//! core had already granted. `shown` and `hidden` are therefore a matched
//! pair, and `lower` calls the second exactly as `raise` calls the first.
//!
//! The chokepoint asks [`PetitionRegistry::prompt_up_for`], keyed by
//! verified **identity** (the IDL says "the principal's own ... other
//! principals' grants are unaffected", and a principal spanning several
//! connections is one principal -- the same keying as the admission cap).
//! P1.7.2 inherited those semantics for free, exactly as predicted:
//! [`crate::consent::grab::ConsentGrab::raise`] calls `mark_prompt_shown`
//! in the same statement sequence that puts the pixels up and seizes the
//! input grab, and **nothing in the chokepoint changed**. The flag is
//! reachable at runtime now that [`crate::session::service_consent_round`]
//! raises a prompt each dispatch round (issue #90).
//!
//! **Prompt selection is FIFO by admission** ([`PetitionRegistry::front_pending`]).
//! Up to [`PetitionConfig::max_pending_global`] petitions can pend at once,
//! and something has to decide which one the human is looking at. The
//! pending table is a `BTreeMap` keyed by a monotonically increasing
//! [`PetitionId`], so "lowest id" is "admitted earliest" is a total,
//! deterministic order that needs no extra bookkeeping (identities that are
//! cooling down are passed over: [`PetitionRegistry::next_to_show`]) -- and the oldest
//! petition is also the one closest to its consent deadline, so serving it
//! first is what keeps a queue from timing out from the back. The embedder
//! raises `next_to_show`, and advances by `lower` then `raise` again.
//! Deliberately **not** `pending_ids`: that one is build-gated to tests and
//! the `scripted-consent` feature, so a deployment build could not have
//! enumerated the table at all.
//!
//! **Realm knowledge is the realm registry's, not this module's** (P1.5.1,
//! issue #30). Admission asks [`RealmRegistry::resolve_for_petition`]
//! whether the name the handle was minted with denotes a petitionable
//! realm, and refuses `unavailable` when it does not -- the IDL's "unknown
//! **or vacant**" pair, deliberately indistinguishable to the client
//! because realm absence is a race, not a protocol error. This module
//! judges no realm facts of its own: which realms exist comes from
//! `realm.toml`, and whether a realm is vacant is
//! [`crate::realm::Realm::admits_petitions`], where P1.5.2/P1.5.3 add
//! lifecycle without touching admission. (Before P1.5.1 this was a
//! hardcoded comparison against the well-known name.) Surface vacancy
//! remains a use-time `no_surface` concern (P1.4.4), never a petition-time
//! lie: a configured realm whose app has not painted is addressable, and
//! authority over it is inert rather than absent.
//!
//! **Policy-check order at admission** (documented determinism):
//! `unavailable` (addressing: which realm) precedes `unsupported` (policy:
//! flags, unserved verb bits, a verb this session's isolation cannot
//! enforce, durable rung, resource granularity)
//! precedes `denied` (the dead-man switch has fired) precedes `layout_held`
//! precedes `busy` (admission).
//! Petitions refused by any of these never enter the pending table, never
//! consume an admission slot, and emit **no** consent transitions -- no
//! prompt lifecycle ever began (the IDL's busy/unavailable flows show
//! exactly this shape).

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use vitrin_protocol::generated::vitrin_grant::{Outcome, Persistence as WirePersistence, Verb};

use crate::consent::{Choice, PromptContent};
use crate::grants::{
    EgressTemplate, GrantId, GrantSpec, GrantTable, HostPins, InsertError, Issuer, Lookup,
    NetSelector, NodeSelector, NodeTarget, PersistenceRung, PinnedAddrs, RealmId, ResourceRef,
    SeenNode, NODE_SCOPABLE_VERBS,
};
use crate::identity::PrincipalIdentity;
use crate::realm::RealmRegistry;
use crate::spawn::isolation::Applied;

/// A core-global, never-reused identifier for one accepted principal
/// connection, minted by [`PetitionRegistry::register_connection`]. The
/// embedder maps it back to the live connection when routing a deferred
/// [`Resolution`]; it is transport bookkeeping, never authority (grant rows
/// deliberately carry no connection field -- see [`crate::grants`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ConnectionId(u64);

impl ConnectionId {
    /// Test-only: a connection id without a registry, so unit tests of pure
    /// consumers (the flight recorder's entry shapes) need not stand one
    /// up. Outside `cfg(test)` ids are minted by
    /// [`PetitionRegistry::register_connection`] and nowhere else.
    #[cfg(test)]
    pub fn from_u64_for_test(raw: u64) -> Self {
        Self(raw)
    }
}

impl fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "conn-{}", self.0)
    }
}

/// A registry-assigned, never-reused identifier for one pending petition.
/// Distinct from every wire id (those are connection-scoped and
/// client-allocated) and from [`GrantId`] (a petition has no grant row
/// unless and until it resolves granted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PetitionId(u64);

#[cfg(test)]
impl PetitionId {
    pub fn from_u64_for_test(raw: u64) -> Self {
        Self(raw)
    }
}

impl fmt::Display for PetitionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "petition-{}", self.0)
    }
}

/// The consent-policy seam (PRD Doc 2 section 5.3): who answers a petition
/// that survives admission. The E7 consent renderer (issues #37-#39) plugs
/// into [`ConsentPolicy::Interactive`] when it lands; the build-gated
/// scripted injector ([`PetitionRegistry::resolve_scripted`]) is a hook
/// over pending petitions, deliberately not a policy variant -- gating the
/// *hook* keeps deployment builds from representing it at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsentPolicy {
    /// Petitions pend for a human decision. Until E7 renders prompts, a
    /// pending petition resolves only by the consent timeout -- fail-closed:
    /// no consent surface means nothing is granted.
    Interactive,
    /// Every admitted petition is granted as requested, immediately --
    /// the walking skeleton and headless CI (plan risk R6). Explicitly
    /// flagged (`--consent=auto-approve`) and loudly logged, at startup and
    /// per grant.
    AutoApprove,
}

/// The highest event-rate ceiling a petition can hold, whatever it asks for.
///
/// 1000 a second is what the fastest mice report, so no honest use meets it;
/// a wire value of 4294967295 used to be stored as asked, which is no limit
/// at all (GHSA-qjrr-fvr4-g8hc).
pub(crate) const MAX_EVENT_RATE: NonZeroU32 = NonZeroU32::new(1000).unwrap();

/// How long an identity waits for its next card after the human refused its
/// **second** one in a row (GHSA-grcc-x9f6-j95q). It doubles with every further
/// one, up to [`COOL_DOWN_MOST`]; an approval, or [`COOL_DOWN_FORGOTTEN`]
/// without a refused card, starts the count over. Refused means denied, timed
/// out on screen, or taken away by a disconnect.
///
/// While a card is up no key or click reaches any app, so without this an
/// agent that holds nothing could keep the human's input for as long as it
/// liked. The first refusal costs nothing, because an honest program asks for
/// several things in turn (`examples/shell` does) and a no to one of them is
/// not a no to the next.
pub(crate) const COOL_DOWN_FIRST: Duration = Duration::from_secs(5);
/// The longest cool-down.
pub(crate) const COOL_DOWN_MOST: Duration = Duration::from_secs(600);
/// How long after a cool-down ended its count is kept.
const COOL_DOWN_FORGOTTEN: Duration = Duration::from_secs(3600);

/// Deployment-tunable petition policy. Defaults are the settled values in
/// the module docs.
///
/// `run_session` constructs the registry with [`Self::for_session`]: no CLI
/// surface overrides the numbers yet, so `consent_timeout` is 120 s in every
/// shipped session. A `--consent-timeout` flag is the obvious next step and
/// is what an *integration* test of the timeout against the shipped binary
/// would need; the in-process tests inject a short one by building the
/// registry directly.
#[derive(Debug, Clone)]
pub(crate) struct PetitionConfig {
    /// How long a pending petition may wait for consent before resolving
    /// `timed_out` (half-open: expired at `admitted_at + consent_timeout`).
    pub consent_timeout: Duration,
    /// Pending-petition admission cap per verified identity, across all of
    /// that identity's connections; excess resolves `busy`.
    pub max_pending_per_identity: usize,
    /// Global ceiling on concurrent-plus-queued prompts; excess resolves
    /// `busy`.
    pub max_pending_global: usize,
    /// The concrete ceiling behind the wire's `max_event_rate = 0`
    /// ("server default, never unlimited"), in events per second.
    pub default_max_event_rate: NonZeroU32,
    /// Whether this session's realms can be held to what a human approved when
    /// they are handed a file ([`Applied::bounds_a_designated_file`]). Where
    /// they cannot, a petition naming `designate_file` resolves `unsupported`.
    pub serves_designate_file: bool,
}

impl PetitionConfig {
    /// The policy of a session whose realms are confined as `applied` says.
    ///
    /// The only constructor outside tests, and it takes the isolation, so no
    /// session can be built that did not say how its realms are confined.
    pub fn for_session(applied: Applied) -> Self {
        Self {
            consent_timeout: Duration::from_secs(120),
            max_pending_per_identity: 4,
            max_pending_global: 16,
            default_max_event_rate: NonZeroU32::new(20).expect("20 is non-zero"),
            serves_designate_file: applied.bounds_a_designated_file(),
        }
    }
}

/// The policy of a session at the shipped isolation default, for tests.
#[cfg(test)]
impl Default for PetitionConfig {
    fn default() -> Self {
        use crate::spawn::isolation::Isolation;
        use vitrin_realm_init::LandlockRequest;
        Self::for_session(Applied::for_test(
            Isolation::Default,
            LandlockRequest::Highest,
        ))
    }
}

/// One decoded, wire-valid petition as the connection server hands it to
/// admission: grammar, the non-zero-verb rule, the multi-`new_id` rule, and
/// the per-connection resource bounds have already been enforced (those are
/// fatal, connection-scoped, and belong to `PrincipalServer`); everything
/// *policy* -- realm existence, flags, rungs, granularity, admission caps,
/// consent -- is decided here, so the petition-policy razor lives in
/// exactly one place.
#[derive(Debug, Clone)]
pub(crate) struct PetitionRequest {
    pub connection: ConnectionId,
    /// The verifier-canonical identity bound to the petitioning connection
    /// (the admission cap keys on it) -- never claimed client text.
    pub identity: PrincipalIdentity,
    /// The name the realm handle was minted with (`get_realm`), unchecked
    /// at mint time by design ("naming is not authority").
    pub realm_name: String,
    /// The co-minted grant handle's wire id on the petitioning connection.
    pub grant_wire_id: u32,
    /// The co-minted consent observer's wire id.
    pub consent_wire_id: u32,
    /// The wire `resource` selector (empty = whole realm; string bound
    /// already enforced by decode).
    pub resource: String,
    /// What the realm view's tree says of the node a `node:` selector names,
    /// as the petition arrives ([`crate::grants::NodeTarget::seen`]); `None`
    /// for any other selector and for a node the tree does not hold. It
    /// decides nothing here: no outcome depends on it, so a petition is still
    /// no probe of the tree.
    pub seen: Option<SeenNode>,
    /// The requested verb set (non-zero; wire-enforced).
    pub verbs: Verb,
    /// Requested lifetime in milliseconds; 0 = bounded by the rung.
    pub expiry_ms: u32,
    /// Requested ceiling in events per second; 0 = server default.
    pub max_event_rate: u32,
    /// The requested persistence rung, as the wire states it (durable
    /// rungs are policy-refused here, not wire errors).
    pub persistence: WirePersistence,
    /// The reserved constraint bits (any set bit is policy-refused
    /// `unsupported`, deliberately never a protocol error).
    pub flags: u32,
}

/// The requested authority of a pending petition, wire defaults resolved
/// at admission (rate 0 -> default ceiling) so approval narrows from a
/// concrete shape.
#[derive(Debug, Clone, Copy)]
struct Requested {
    verbs: Verb,
    persistence: PersistenceRung,
    expiry_ms: u32,
    max_event_rate: NonZeroU32,
}

/// One pending petition: everything resolution needs, held until consent,
/// timeout, or withdrawal.
#[derive(Debug)]
struct PendingPetition {
    connection: ConnectionId,
    identity: PrincipalIdentity,
    realm: RealmId,
    grant_wire_id: u32,
    consent_wire_id: u32,
    requested: Requested,
    /// What within the realm the petition asks for, as admission parsed it
    /// (P2.2.6): carried unchanged to the row, never re-read from the wire.
    resource: ResourceRef,
    /// The addresses an `egress` petition's hosts lead to, each from when it
    /// was looked up. Empty on every other petition.
    pinned: HostPins,
    /// `admitted_at + consent_timeout`; expired (fail-closed, half-open)
    /// once `now >= deadline`.
    deadline: Instant,
    /// Whether this petition's consent prompt is currently on screen
    /// (module docs: the `consent_held` mapping). Set by
    /// [`PetitionRegistry::mark_prompt_shown`] -- E7's renderer when it
    /// lands, tests today -- and implicitly cleared when the petition
    /// leaves the pending table.
    prompt_shown: bool,
    /// The petitioned realm's program, kept **only** when the petition
    /// names `realm_launch` (WS-E.1.1, issue #207): what the consent card
    /// has to show, because approving that verb approves starting *this*
    /// program.
    ///
    /// Resolved here, at admission, from the same [`RealmRegistry`] lookup
    /// that decided the realm exists -- so [`Self::prompt_content`] stays a
    /// pure function of pending state and the renderer never gains a second
    /// route from configuration to the screen. `None` for every other
    /// petition, so no card names a program the human is not being asked
    /// about.
    launch_command: Option<crate::realm::AuditedCommand>,
}

impl PendingPetition {
    /// Whether every host it names has been looked up, so that it can be shown
    /// and granted.
    fn is_looked_up(&self) -> bool {
        self.pinned.cover(&self.resource)
    }

    /// The hosts that are still to be, each once.
    fn hosts_to_look_up(&self) -> Vec<String> {
        let mut hosts: Vec<String> = Vec::new();
        for net in self.resource.endpoints() {
            let host = net.host();
            if self.pinned.of(host).is_none() && !hosts.iter().any(|h| h == host) {
                hosts.push(host.to_owned());
            }
        }
        hosts
    }
}

/// The effective authority a granted resolution carries -- what the
/// consent decision actually chose, possibly narrower than requested, and
/// exactly what `vitrin_grant.resolved` echoes and the grant row states.
/// `expiry_ms` stays wire-shaped (`0` = bounded by the rung) so the
/// resolved event never needs a lossy conversion.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EffectiveAuthority {
    pub verbs: Verb,
    pub persistence: PersistenceRung,
    pub expiry_ms: u32,
    /// Stated on the row for the chokepoint's token bucket (P1.4.4);
    /// deliberately not echoed in `resolved` (the IDL: throttling is
    /// discovered operationally).
    pub max_event_rate: NonZeroU32,
}

/// One approved-but-not-yet-active grant: the consent decision's full
/// output, carried by [`Verdict::Granted`] in place of a row id. The
/// grant-table row is deliberately **not** minted at decision time --
/// `PrincipalServer::deliver_resolution` inserts it in the same
/// single-threaded step that flips the wire handle (module docs: a
/// decision-time row would be invisible to the teardown scan until
/// delivery, and a connection dying in that window would orphan live
/// authority).
#[derive(Debug, Clone)]
pub(crate) struct ApprovedGrant {
    /// The petitioner's verifier-canonical identity: the row's
    /// `principal_id`.
    pub identity: PrincipalIdentity,
    /// The petitioned realm: the row's `realm_id`.
    pub realm: RealmId,
    /// What the consent decision actually chose (possibly narrower than
    /// requested): echoed by `resolved` and stated on the row.
    pub effective: EffectiveAuthority,
    /// What within the realm the row covers: the resource the petition
    /// named, as admission parsed it (P2.2.6). A consent decision narrows
    /// verbs, rung, expiry and rate; it never widens or changes this.
    pub resource: ResourceRef,
    /// The addresses the human approved, for an `egress` grant: the row's
    /// `pinned_addrs`.
    pub pinned: Option<HostPins>,
    /// Which consent path decided: the row's provenance column.
    pub issuer: Issuer,
}

/// The resource a petition's `resource` selector names, when this core
/// serves it; `None` resolves the petition `unsupported` whole.
///
/// - null or empty: the whole realm, as in version 1;
/// - `node:ID` (P2.2.6): one node of the realm view's semantic tree and its
///   subtree, **only when every requested verb is one a node can scope**
///   ([`NODE_SCOPABLE_VERBS`]). A `node:` petition that also asks to arrange
///   the realm, launch it, designate a file to it or open a connection would
///   hold authority the selector cannot narrow, so it is refused rather than
///   granted wider than it reads.
///
/// - `net:HOST:PORT` (P2.7.3): one outbound endpoint, **only for `egress`
///   and nothing beside it**. An endpoint narrows no other verb, and no other
///   resource says where `egress` may go: `egress` over the whole realm would
///   be a connection to anywhere, so it is refused as well.
///
/// - `egress_template:NAME` (P2.7.5): every endpoint the template `NAME` of
///   `realm` lists, on `net:`'s terms. It is read here once, and the petition
///   carries the list from here on. A name this realm has no template for is
///   refused like any selector this core does not serve.
///
/// Everything else is `None`: `surface:` (no deployment serves it), a `file:`
/// or `dir:` named here (the powerbox's selectors name a kind, chosen at the
/// picker, never a petition's resource), and any selector that does not
/// parse. Whether a `node:` id is in the view's tree
/// is **not** asked here: admission must not answer which ids exist to a
/// petitioner that holds nothing yet, and the answer would be stale by the
/// first use anyway. A grant over an id the tree no longer has covers
/// nothing, which the chokepoint enforces at every use.
fn served_resource(
    selector: &str,
    seen: Option<SeenNode>,
    verbs: Verb,
    realm: &RealmId,
    realms: &RealmRegistry,
) -> Option<ResourceRef> {
    if verbs.contains(Verb::EGRESS) {
        if verbs != Verb::EGRESS {
            return None;
        }
        return match selector.strip_prefix(EgressTemplate::PREFIX) {
            Some(name) => realms
                .egress_template(realm, name)
                .cloned()
                .map(ResourceRef::Template),
            None => NetSelector::parse(selector).ok().map(ResourceRef::Net),
        };
    }
    if selector.is_empty() {
        return Some(ResourceRef::WholeRealm);
    }
    let selector = NodeSelector::parse(selector).ok()?;
    (verbs.bits() & !NODE_SCOPABLE_VERBS == 0)
        .then_some(ResourceRef::Node(NodeTarget { selector, seen }))
}

impl PetitionRequest {
    /// Every endpoint this petition's card would show, for the journal: what
    /// [`PetitionRegistry::admit`] reads its selector as, and nothing for one it
    /// does not serve.
    pub(crate) fn endpoints(&self, realms: &RealmRegistry) -> Vec<NetSelector> {
        realms
            .resolve_for_petition(&self.realm_name)
            .and_then(|realm| served_resource(&self.resource, self.seen, self.verbs, realm, realms))
            .map(|resource| resource.endpoints().to_vec())
            .unwrap_or_default()
    }
}

impl ApprovedGrant {
    /// Write this approval's row at the delivery instant `now`: the single
    /// decision-to-row conversion, shared by every consent path
    /// (auto-approve, scripted; E7's human approval joins it) and called
    /// from the single delivery site, so effective-to-row conversion can
    /// never fork. Fallible only as defense in depth: every decision was
    /// validated before it became an approval.
    pub fn insert_row(
        &self,
        grants: &mut GrantTable,
        now: Instant,
    ) -> Result<GrantId, InsertError> {
        let expiry = match self.effective.expiry_ms {
            0 => None,
            ms => Some(Duration::from_millis(u64::from(ms))),
        };
        grants.insert(
            GrantSpec {
                principal_id: self.identity.clone(),
                realm_id: self.realm.clone(),
                resource_ref: self.resource.clone(),
                verbs: self.effective.verbs,
                expiry,
                max_event_rate: self.effective.max_event_rate,
                persistence: self.effective.persistence,
                issuer: self.issuer,
                pinned_addrs: self.pinned.clone(),
            },
            now,
        )
    }
}

/// How one petition resolved.
#[derive(Debug, Clone)]
pub(crate) enum Verdict {
    /// Approved: `resolved(granted, ...)` carries `grant.effective`, and
    /// the delivery step mints the row -- authority is active as of
    /// delivery, never before.
    Granted { grant: ApprovedGrant },
    /// Any non-`granted` outcome; `resolved` carries zeroed trailing
    /// arguments. Constructed only by this module, never with
    /// [`Outcome::Granted`].
    Declined { outcome: Outcome },
}

/// One petition resolution, ready for delivery on the petitioner's
/// connection: the registry decides, `PrincipalServer::deliver_resolution`
/// speaks. `emit_closed` says whether a consent lifecycle existed for this
/// petition (admission-refused petitions never began one, so they emit no
/// consent transitions at all).
#[derive(Debug, Clone)]
pub(crate) struct Resolution {
    pub connection: ConnectionId,
    pub grant_wire_id: u32,
    pub consent_wire_id: u32,
    pub emit_closed: bool,
    pub verdict: Verdict,
}

/// What admission decided: resolved on the spot (policy refusal or
/// auto-approve) or pending for a consent decision.
#[derive(Debug)]
pub(crate) enum Admission {
    Resolved(Resolution),
    Pending {
        petition: PetitionId,
    },
    /// Approved by policy once its hosts have been looked up: pending, with no
    /// prompt to come.
    LookingUp,
}

/// Where one pending petition's consent-prompt events must be sent: the
/// petitioner's connection and the `vitrin_consent` object it minted.
///
/// Returned by [`PetitionRegistry::pending_route`] so the consent surface
/// (P1.7.2) can emit `vitrin_consent.state(shown)` when it raises a prompt
/// without holding a reference to the petition table's private rows. The
/// registry decides; `PrincipalServer` speaks -- the same division every
/// other petition event already follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptRoute {
    pub connection: ConnectionId,
    pub consent_wire_id: u32,
}

/// Why [`PetitionRegistry::resolve_human`] refused a decision taken on the
/// consent prompt. Both cases leave the petition exactly as it was --
/// fail-closed, the same posture the scripted injector takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HumanDecisionError {
    /// No pending petition with this id: it timed out, was withdrawn with
    /// its connection, or was already decided. The exactly-once guard,
    /// typed -- and the reason a decision drained from the grab carries its
    /// petition id rather than being applied to whatever is pending now.
    NotPending,
    /// The chosen rung would outlive the petitioned one. Unreachable
    /// through the prompt (it only draws rungs that
    /// [`PersistenceRung::narrows`] admits, the same predicate checked
    /// here), so this is the fail-closed backstop against a UI bug rather
    /// than a reachable outcome.
    WouldWiden,
    /// A host of the petition has not been looked up, so there is no telling what
    /// was approved. Unreachable through the prompt, which is not drawn before
    /// that ([`PetitionRegistry::prompt_content`]).
    NotLookedUp,
}

impl fmt::Display for HumanDecisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HumanDecisionError::NotPending => f.write_str("no such pending petition"),
            HumanDecisionError::WouldWiden => {
                f.write_str("the chosen rung outlives the petitioned one")
            }
            HumanDecisionError::NotLookedUp => {
                f.write_str("the petitioned host has not been looked up")
            }
        }
    }
}

/// A decision injected through the build-gated scripted-consent hook: what
/// the consent surface (or the auto-approve policy) would have decided,
/// driven programmatically by a test harness.
#[cfg(any(test, feature = "scripted-consent"))]
#[derive(Debug, Clone, Copy)]
pub(crate) enum ScriptedDecision {
    /// Approve with this effective authority, which MUST NOT widen the
    /// petition: `verbs` a non-empty subset of the requested set,
    /// `persistence` no longer-lived than the requested rung, `expiry_ms`
    /// no later than the requested bound (`0` = keep rung-bounded, legal
    /// only when the petition itself was rung-bounded).
    Approve {
        verbs: Verb,
        persistence: PersistenceRung,
        expiry_ms: u32,
    },
    /// The human said no.
    Deny,
}

/// Why [`PetitionRegistry::resolve_scripted`] refused a scripted decision.
/// Every case leaves the petition exactly as it was (pending petitions stay
/// pending) -- fail-closed against harness bugs.
#[cfg(any(test, feature = "scripted-consent"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptedError {
    /// No pending petition with this id (never admitted, already resolved,
    /// or withdrawn) -- the exactly-once guard, typed.
    NotPending,
    /// The decision would widen or void the petitioned authority; the
    /// detail names the offending dimension.
    InvalidDecision(&'static str),
}

#[cfg(any(test, feature = "scripted-consent"))]
impl fmt::Display for ScriptedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScriptedError::NotPending => f.write_str("no such pending petition"),
            ScriptedError::InvalidDecision(detail) => {
                write!(f, "scripted decision refused: {detail}")
            }
        }
    }
}

/// The core-global pending-petition table and consent-policy seam. One
/// instance per core process, beside the one [`GrantTable`]; the
/// per-connection `PrincipalServer`s feed it admissions and deliver its
/// resolutions.
#[derive(Debug)]
pub(crate) struct PetitionRegistry {
    policy: ConsentPolicy,
    config: PetitionConfig,
    /// Pending petitions, keyed by ascending admission order (ids are
    /// minted monotonically), which makes expiry and enumeration
    /// deterministic.
    pending: BTreeMap<PetitionId, PendingPetition>,
    /// Identities a human refused, and until when they may not have a card.
    /// Bounded by the configured identities: only a verified one petitions.
    refused: CoolDowns,
    /// The dead-man switch fired: every petition from here on is `denied`.
    sealed: bool,
    next_petition_id: u64,
    next_connection_id: u64,
}

/// What one identity's refused cards cost it. See [`COOL_DOWN_FIRST`].
#[derive(Debug, Clone, Copy)]
struct CoolDown {
    in_a_row: u32,
    until: Instant,
}

/// Who had a card refused, and until when each may not have another
/// ([`COOL_DOWN_FIRST`]). Consent cards and file pickers each keep one of
/// these: a no to one kind says nothing about the other.
#[derive(Debug, Default)]
pub(crate) struct CoolDowns(BTreeMap<PrincipalIdentity, CoolDown>);

impl CoolDowns {
    pub fn cooling(&self, identity: &PrincipalIdentity, now: Instant) -> bool {
        self.0.get(identity).is_some_and(|r| now < r.until)
    }

    /// Start, or lengthen, this identity's cool-down.
    pub fn refused(&mut self, identity: &PrincipalIdentity, now: Instant) {
        let in_a_row = match self.0.get(identity) {
            Some(r) if now.saturating_duration_since(r.until) < COOL_DOWN_FORGOTTEN => {
                r.in_a_row.saturating_add(1)
            }
            _ => 1,
        };
        let wait = match in_a_row {
            1 => Duration::ZERO,
            n => COOL_DOWN_FIRST
                .saturating_mul(1 << (n - 2).min(16))
                .min(COOL_DOWN_MOST),
        };
        tracing::info!(%identity, in_a_row, ?wait, "a card was refused; this identity waits");
        let until = now + wait;
        self.0
            .insert(identity.clone(), CoolDown { in_a_row, until });
    }

    /// The human said yes: the count starts over.
    pub fn accepted(&mut self, identity: &PrincipalIdentity) {
        self.0.remove(identity);
    }
}

impl PetitionRegistry {
    pub fn new(policy: ConsentPolicy, config: PetitionConfig) -> Self {
        Self {
            policy,
            config,
            pending: BTreeMap::new(),
            refused: CoolDowns::default(),
            sealed: false,
            next_petition_id: 1,
            next_connection_id: 1,
        }
    }

    /// Mint a never-reused id for one accepted principal connection (the
    /// embedder calls this at accept and hands the id to
    /// `PrincipalServer::new`).
    pub fn register_connection(&mut self) -> ConnectionId {
        let id = ConnectionId(self.next_connection_id);
        self.next_connection_id += 1;
        id
    }

    /// Admit one wire-valid petition: run the policy checks in the
    /// documented order (`unavailable` -> `unsupported` -> `denied` after the
    /// dead-man switch -> `layout_held` -> `busy`), then
    /// either resolve on the spot (policy refusal, or auto-approve
    /// approval) or enter it pending for a consent decision. Infallible by
    /// construction: admission decides, it never writes the grant table --
    /// rows are minted at delivery (module docs).
    ///
    /// `realms` is the core's realm registry (P1.5.1), consulted for the
    /// addressing check only; this module holds no realm state of its own.
    ///
    /// `layout_arrange_held` is the grant table's answer to
    /// [`GrantTable::any_live_holder_of`], resolved by the caller for the
    /// same reason `enforcement::UseEnv::realm_view` and `grant_realm` are:
    /// this module holds no grant state, and taking the table as a parameter
    /// here would give petition admission a second view of authority beside
    /// the one the chokepoint queries.
    ///
    /// [`GrantTable::any_live_holder_of`]: crate::grants::GrantTable::any_live_holder_of
    pub fn admit(
        &mut self,
        req: PetitionRequest,
        now: Instant,
        realms: &RealmRegistry,
        layout_arrange_held: bool,
    ) -> Admission {
        let declined = |outcome: Outcome| {
            Admission::Resolved(Resolution {
                connection: req.connection,
                grant_wire_id: req.grant_wire_id,
                consent_wire_id: req.consent_wire_id,
                // Refused at admission: no consent lifecycle ever began.
                emit_closed: false,
                verdict: Verdict::Declined { outcome },
            })
        };

        // Addressing first: which realm is being asked about. Realm absence
        // is a race, not a protocol error (IDL), and unknown and vacant are
        // one answer here by design -- the registry collapses them so a
        // petitioner cannot probe which realms merely exist.
        let Some(realm) = realms.resolve_for_petition(&req.realm_name).cloned() else {
            return declined(Outcome::Unavailable);
        };

        // Policy refusals, each "honest refusal rather than
        // accepted-and-unenforced" (IDL): a set reserved flag bit, a
        // durable rung without provenance, a resource selector this core
        // does not serve, a defined verb this core does not serve.
        if req.flags != 0 {
            return declined(Outcome::Unsupported);
        }
        // A verb bit the IDL defines but this core does not enforce.
        // vitrin-verb-set: unserved-verbs = observe_cursor
        // One today: `observe_cursor` (D-017).
        // `layout_arrange` and `layout_focus` left that set at WS-E.1.4,
        // `realm_launch` at WS-E.1.1, `designate_file` at P2.6.6 and `egress`
        // at P2.7.3, each when the core gained the mechanism its refusal
        // stood for. The
        // set itself is derived (`UNSERVED_VERB_BITS`), so this comment is
        // the only thing here that could go stale -- and `cargo xtask
        // verb-sets --check` reads the marker line above so that it cannot.
        // Refused **whole**, never narrowed to the served
        // remainder: narrowing is the human's move at consent time, and
        // silently dropping a requested verb would leave the agent
        // believing it holds authority nothing checks. The wire keeps
        // these bits in range precisely so this is a recoverable
        // `unsupported` rather than a fatal `invalid_argument`.
        //
        // This also subsumes, today, the one verb-composition rule the IDL
        // states: `observe_cursor` is meaningful only alongside `observe`,
        // and naming it alone resolves `unsupported`. This core refuses
        // `observe_cursor` in every combination, so no separate check can
        // be distinguished from this one -- whoever begins to serve the
        // verb (M2) must add the pairing check here, because deleting the
        // bit from `UNSERVED_VERB_BITS` deletes the only thing enforcing it.
        if req.verbs.bits() & crate::grants::UNSERVED_VERB_BITS != 0 {
            return declined(Outcome::Unsupported);
        }
        // A verb this core serves and this session cannot enforce (issue #350,
        // D-058). Refused here, before anybody is asked: a grant the human
        // approved and nothing holds is what "a deployment MUST NOT grant a
        // verb it does not enforce" (IDL) is there to prevent. Whole, like the
        // refusal above.
        if req.verbs.contains(Verb::DESIGNATE_FILE) && !self.config.serves_designate_file {
            return declined(Outcome::Unsupported);
        }
        let Ok(rung) = PersistenceRung::try_from(req.persistence) else {
            return declined(Outcome::Unsupported);
        };
        // The resource selector: the whole realm, a `node:` the requested
        // verbs can all be scoped to (P2.2.6), or what an `egress` connects to:
        // one `net:` endpoint (P2.7.3) or a template of this realm's (P2.7.5).
        // Every other selector is refused whole, like an unserved verb bit.
        let Some(resource) = served_resource(&req.resource, req.seen, req.verbs, &realm, realms)
        else {
            return declined(Outcome::Unsupported);
        };

        // The human pulled the off-switch (GHSA-grcc-x9f6-j95q). That was the
        // answer to this petition too, under every policy: no card, no grant.
        if self.sealed {
            return declined(Outcome::Denied);
        }

        // D-018(4)'s single-holder rule: at most one live grant carries
        // `layout_arrange` per output, and there is exactly one output.
        //
        // **Ordered after `unsupported` and before `busy`**, and neither
        // neighbour is arbitrary. After `unsupported`, because a deployment
        // that does not serve the verb has no holders to contend with and
        // must answer that it does not serve it -- telling a client the
        // authority is *taken* when it is not even offered would send it
        // back to poll forever. Before `busy`, because `busy` is the
        // consent-fatigue valve and this petition is never going to reach a
        // prompt: it costs the human nothing, so it must not be refused for
        // the human's sake.
        //
        // **Admission-time, not use-time.** Contention here is about who
        // *holds* the authority, not about one use of it; a use-time answer
        // would let two principals both believe they hold arrangement and
        // discover otherwise one request at a time.
        //
        // Both halves are checked. A live row is the holder proper; a
        // *pending* petition naming the verb is a holder-in-waiting, and
        // omitting it would let two petitions race through a human's two
        // approvals and mint two holders -- which is exactly the state this
        // rule exists to make unreachable. The pending half is this
        // module's own state; the live half is the caller's answer from the
        // grant table.
        if req.verbs.contains(Verb::LAYOUT_ARRANGE)
            && (layout_arrange_held
                || self
                    .pending
                    .values()
                    .any(|p| p.requested.verbs.contains(Verb::LAYOUT_ARRANGE)))
        {
            return declined(Outcome::LayoutHeld);
        }

        // Admission caps: per verified identity across all its connections,
        // and the global prompt ceiling; and the cool-down after a refused
        // card. Excess resolves busy -- the consent-fatigue valve -- and
        // consumes nothing.
        if self.refused.cooling(&req.identity, now)
            || self.pending_for_identity(&req.identity) >= self.config.max_pending_per_identity
            || self.pending.len() >= self.config.max_pending_global
        {
            return declined(Outcome::Busy);
        }

        let requested = Requested {
            verbs: req.verbs,
            persistence: rung,
            expiry_ms: req.expiry_ms,
            max_event_rate: self.resolve_rate(req.max_event_rate),
        };

        let petition = PetitionId(self.next_petition_id);
        self.next_petition_id += 1;
        // The one configuration fact a card may name, resolved here
        // and only for the verb it belongs to (WS-E.1.1). Asked of
        // the same registry that already said this realm exists, so
        // there is one lookup and one authority for what the realm
        // runs. Unreachable `None` for a resolved realm; a card that
        // could not name the program simply does not claim to.
        let launch_command = if requested.verbs.contains(Verb::REALM_LAUNCH) {
            realms
                .get(realm.as_str())
                .map(|r| r.spawn().audited_command())
        } else {
            None
        };
        // Fail-closed on an unrepresentable deadline (absurd
        // configured timeout): collapse to immediate expiry, never
        // to a never-expiring prompt.
        let deadline = now.checked_add(self.config.consent_timeout).unwrap_or(now);
        let mut pinned = HostPins::default();
        for net in resource.endpoints() {
            let address = net.address().and_then(|ip| PinnedAddrs::new(&[ip]));
            if let Some(address) = address {
                pinned.pin(net.host(), address);
            }
        }
        let pending = PendingPetition {
            connection: req.connection,
            identity: req.identity,
            realm,
            grant_wire_id: req.grant_wire_id,
            consent_wire_id: req.consent_wire_id,
            requested,
            resource,
            pinned,
            deadline,
            // Born queued; the renderer (P1.7.2) flips this
            // when the prompt actually reaches the screen.
            prompt_shown: false,
            launch_command,
        };
        let looking_up = !pending.is_looked_up();
        self.pending.insert(petition, pending);
        match self.policy {
            ConsentPolicy::Interactive => Admission::Pending { petition },
            ConsentPolicy::AutoApprove if looking_up => Admission::LookingUp,
            ConsentPolicy::AutoApprove => Admission::Resolved(self.auto_approve(petition)),
        }
    }

    /// Grant `petition` by policy: effective = requested, verbatim (module
    /// docs). Narrowing is the human's move, and this policy has no human.
    ///
    /// # Panics
    ///
    /// Panics if `petition` is not pending, on [`Self::finish`]'s terms.
    fn auto_approve(&mut self, petition: PetitionId) -> Resolution {
        let pending = &self.pending[&petition];
        let requested = pending.requested;
        // The loud per-approval log the auto-approve policy owes
        // (plan risk R6), beside the startup warning. No row id
        // yet: the row is minted at delivery (module docs), so
        // this names the decision, not the row.
        tracing::warn!(
            identity = %pending.identity,
            verbs = requested.verbs.bits(),
            "consent AUTO-APPROVE: petition granted without a human decision"
        );
        let effective = EffectiveAuthority {
            verbs: requested.verbs,
            persistence: requested.persistence,
            expiry_ms: requested.expiry_ms,
            max_event_rate: requested.max_event_rate,
        };
        self.finish(petition, Some(effective), Issuer::AutoApprovePolicy)
    }

    /// The petitions that wait for a host to be looked up, oldest first, each
    /// with who petitioned and every host it still waits for.
    pub fn to_look_up(&self) -> Vec<(PetitionId, PrincipalIdentity, Vec<String>)> {
        self.pending
            .iter()
            .filter(|(_, p)| !p.is_looked_up())
            .map(|(&id, p)| (id, p.identity.clone(), p.hosts_to_look_up()))
            .collect()
    }

    /// Take what looking up `host` for `petition` came to (P2.7.4). From here
    /// on that is what the petition is for: the prompt shows these addresses,
    /// an approval pins them, and nothing looks the host up for it again.
    ///
    /// The resolution, if that is the end of it: `granted` under auto-approve
    /// with the last of its hosts, and `unavailable` under any policy with the
    /// first that has no address. `None` for a petition that still waits, for
    /// its human or for another host, and for one that is no longer pending or
    /// was not waiting for this.
    pub fn looked_up(
        &mut self,
        petition: PetitionId,
        host: &str,
        found: &Lookup,
    ) -> Option<Resolution> {
        let pending = self.pending.get_mut(&petition)?;
        if !pending.hosts_to_look_up().iter().any(|h| h == host) {
            return None;
        }
        let Some(addresses) = found.as_deref().ok().and_then(PinnedAddrs::new) else {
            tracing::info!(
                identity = %pending.identity,
                resource = ?pending.resource,
                host,
                ?found,
                "a petitioned host has no address"
            );
            let outcome = Outcome::Unavailable;
            return Some(self.settle(petition, |_| Verdict::Declined { outcome }));
        };
        pending.pinned.pin(host, addresses);
        let granted = pending.is_looked_up() && matches!(self.policy, ConsentPolicy::AutoApprove);
        granted.then(|| self.auto_approve(petition))
    }

    /// Resolve `timed_out` every pending petition whose deadline has
    /// passed at `now` (half-open, fail-closed: expired at exactly the
    /// deadline). Returns the resolutions in admission order; the embedder
    /// routes each to its connection's `deliver_resolution`.
    pub fn expire_due(&mut self, now: Instant) -> Vec<Resolution> {
        let due: Vec<PetitionId> = self
            .pending
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(&id, _)| id)
            .collect();
        due.into_iter()
            .map(|id| {
                let p = self
                    .pending
                    .remove(&id)
                    .expect("due id was just observed in the map");
                // Only a card the human had in front of them: a petition that
                // waited its whole life in the queue cost them nothing.
                if p.prompt_shown {
                    self.refused.refused(&p.identity, now);
                }
                Resolution {
                    connection: p.connection,
                    grant_wire_id: p.grant_wire_id,
                    consent_wire_id: p.consent_wire_id,
                    // A consent lifecycle existed (the petition pended);
                    // close it before the terminal.
                    emit_closed: true,
                    verdict: Verdict::Declined {
                        outcome: Outcome::TimedOut,
                    },
                }
            })
            .collect()
    }

    /// Withdraw every pending petition of one closing connection, with no
    /// events (module docs: the prompt disappears with the petitioner).
    /// Returns how many petitions were withdrawn, for the teardown log.
    ///
    /// A card taken off the screen this way counts as a refused one, or
    /// disconnecting just before the human answers would be a way to hold
    /// their input for ever and never be told no.
    pub fn withdraw_connection(&mut self, connection: ConnectionId, now: Instant) -> usize {
        let shown = self
            .pending
            .values()
            .find(|p| p.connection == connection && p.prompt_shown)
            .map(|p| p.identity.clone());
        if let Some(identity) = shown {
            self.refused.refused(&identity, now);
        }
        let before = self.pending.len();
        self.pending.retain(|_, p| p.connection != connection);
        before - self.pending.len()
    }

    /// Concurrent-plus-queued prompt count (the global ceiling's measure;
    /// the E7 prompt queue reads the same number).
    pub fn pending_total(&self) -> usize {
        self.pending.len()
    }

    /// Record that `petition`'s consent prompt is now on screen (module
    /// docs: the `consent_held` mapping). [`ConsentGrab::raise`] calls this
    /// at the same moment it emits `vitrin_consent.state(shown)`, driven at
    /// runtime by [`crate::session::service_consent_round`] (issue #90).
    /// Returns whether the petition was pending (a resolved or withdrawn
    /// petition has no prompt to show -- `false`, nothing recorded).
    pub fn mark_prompt_shown(&mut self, petition: PetitionId) -> bool {
        match self.pending.get_mut(&petition) {
            Some(pending) => {
                pending.prompt_shown = true;
                true
            }
            None => false,
        }
    }

    /// Record that `petition`'s prompt is no longer on screen **while the
    /// petition is still pending** -- the matched counterpart of
    /// [`Self::mark_prompt_shown`], called by
    /// [`crate::consent::grab::ConsentGrab::lower`].
    ///
    /// Needed because `shown` is not only ended by resolution. A prompt
    /// queue advances by lowering one card and raising the next, and the
    /// lowered petition goes back to being merely `queued` -- nothing on
    /// screen, no input grab, so by the IDL's own definition no prompt is
    /// "up" for it and `consent_held` must stop holding. Without this the
    /// flag was write-once and the first petition of any queue kept
    /// refusing its principal's actuations until it timed out (module
    /// docs).
    ///
    /// Returns whether the petition was pending. `false` -- a petition that
    /// already left the table -- is the ordinary resolution path and not an
    /// error: the entry that carried the flag is gone, so there is nothing
    /// left to clear.
    pub fn mark_prompt_hidden(&mut self, petition: PetitionId) -> bool {
        match self.pending.get_mut(&petition) {
            Some(pending) => {
                pending.prompt_shown = false;
                true
            }
            None => false,
        }
    }

    /// When `petition` resolves `timed_out` if no human answers it
    /// (`admitted_at + consent_timeout`), or `None` once it is no longer
    /// pending.
    ///
    /// Read by [`crate::consent::grab::ConsentGrab::raise`] so the grab
    /// carries its own prompt's expiry: a grab that outlived its petition
    /// would hold the human's physical input hostage with nothing behind
    /// it, and the grab must be able to let go on its own rather than
    /// trusting every embedder to notice. The deadline travels *into* the
    /// grab rather than the grab asking the registry per event, because the
    /// router's hook point holds no registry borrow.
    pub fn pending_deadline(&self, petition: PetitionId) -> Option<Instant> {
        Some(self.pending.get(&petition)?.deadline)
    }

    /// The front of the queue: the lowest pending
    /// id, i.e. the earliest admitted (module docs: prompt selection is
    /// FIFO by admission, and `PetitionId`s are handed out monotonically
    /// into a `BTreeMap`, so this is a total deterministic order).
    ///
    /// Ungated on purpose, unlike `pending_ids` (build-gated to tests and
    /// the `scripted-consent` feature): without this a deployment build
    /// could learn a `PetitionId` only from [`Admission::Pending`] at admit
    /// time and would have to keep a shadow queue with its own ordering --
    /// an invitation for the order the human sees to diverge from the order
    /// the core admitted. It exposes nothing [`Self::pending_total`] and
    /// [`Self::prompt_content`] do not.
    pub fn front_pending(&self) -> Option<PetitionId> {
        self.pending.keys().next().copied()
    }

    /// The petition to put on screen now: [`Self::front_pending`], passing over
    /// identities that are cooling down. Theirs stay queued, and come up when
    /// the cool-down ends if they have not timed out by then. So does one whose
    /// hosts are still being looked up: a slow resolver holds up nobody else.
    pub fn next_to_show(&self, now: Instant) -> Option<PetitionId> {
        self.pending
            .iter()
            .find(|(_, p)| !self.refused.cooling(&p.identity, now) && p.is_looked_up())
            .map(|(&id, _)| id)
    }

    /// Deny everything from here on: the dead-man switch, for petitions.
    /// [`GrantTable::seal_dead_man`]'s sibling, called beside it.
    pub fn seal_dead_man(&mut self) {
        self.sealed = true;
    }

    /// What the consent prompt for `petition` may say (P1.7.1, E7).
    ///
    /// **The only non-test constructor of [`PromptContent`]**, which is what
    /// makes "the prompt renders core-validated data, never free client text"
    /// (the IDL's `vitrin_consent` page) structural rather than a rule
    /// someone has to keep applying: the renderer has no way to obtain
    /// content that did not come out of a pending petition, and the type it
    /// receives has no free-text field to smuggle anything through (see
    /// [`crate::consent`]).
    ///
    /// Note which realm value travels: `self.realm` is the **registry's**
    /// [`RealmId`], resolved at admission from `realm.toml`, not the name the
    /// client minted its realm handle with. The requested name is never
    /// stored, so it can never reach a screen.
    ///
    /// `None` when the petition is not pending -- resolved, timed out, or
    /// withdrawn. A prompt for a petition that no longer exists must not be
    /// renderable at all, which is the same exactly-once property removal
    /// from this table already gives every other consumer. `None` as well while
    /// a host is being looked up: a card that could not name the addresses
    /// would ask for something other than what is granted.
    pub fn prompt_content(&self, petition: PetitionId) -> Option<PromptContent> {
        let pending = self.pending.get(&petition)?;
        if !pending.is_looked_up() {
            return None;
        }
        Some(PromptContent {
            principal: pending.identity.clone(),
            realm: pending.realm.clone(),
            verbs: pending.requested.verbs,
            persistence: pending.requested.persistence,
            expiry_ms: pending.requested.expiry_ms,
            max_event_rate: pending.requested.max_event_rate,
            // Resolved at admission, from the registry, for `realm_launch`
            // petitions only -- see [`PendingPetition::launch_command`].
            command: pending.launch_command.clone(),
            node: pending.resource.node_target(),
            endpoints: pending.resource.endpoints().to_vec(),
            pinned: pending.pinned.clone(),
            // **Always `None`, and this is the site that makes that true.**
            // A petition is an ask the core can answer with yes or no; it
            // carries nothing to browse. The interactive panel exists for a
            // surface that has something to choose FROM -- the core-drawn
            // file picker (P2.6.6 / issue #190) -- and that surface does not
            // exist yet. Written out rather than left to a `..Default`
            // precisely so the day something does construct a panel, it is
            // a visible edit here and not an inherited default.
            panel: None,
        })
    }

    /// Where `petition`'s consent-prompt events go: its petitioner's
    /// connection and consent object (P1.7.2). `None` once the petition is
    /// no longer pending -- a `state` event for a resolved petition would
    /// violate the IDL's "every `state` is delivered before `resolved`",
    /// and this returning `None` is what makes that unrepresentable rather
    /// than merely avoided.
    pub fn pending_route(&self, petition: PetitionId) -> Option<PromptRoute> {
        let pending = self.pending.get(&petition)?;
        Some(PromptRoute {
            connection: pending.connection,
            consent_wire_id: pending.consent_wire_id,
        })
    }

    /// Whether this verified identity currently has a consent prompt **on
    /// screen** for any of its pending petitions, across all of its
    /// connections -- the `consent_held` judgement the enforcement
    /// chokepoint (P1.4.4) consults for actuations (module docs: `shown`
    /// holds, `queued` does not, and resolution/withdrawal ends the hold
    /// by removing the entry).
    pub fn prompt_up_for(&self, identity: &PrincipalIdentity) -> bool {
        self.pending
            .values()
            .any(|p| p.prompt_shown && p.identity == *identity)
    }

    /// **The production consent path** (P1.7.2): resolve one pending
    /// petition with the decision a human took on the core-rendered prompt.
    ///
    /// This is the sibling of [`resolve_scripted`](Self::resolve_scripted),
    /// not a caller of it: that injector is compiled only under `cfg(test)`
    /// or the `scripted-consent` feature precisely so a deployment build
    /// cannot represent it, and routing real human decisions through it
    /// would defeat that -- as well as recording every human approval under
    /// [`Issuer::ScriptedConsent`], a lie in exactly the log a session is
    /// reconstructed from. Both paths share [`Self::finish`], so the
    /// pending-entry removal, the exactly-once property, and the
    /// [`Resolution`] shape cannot fork between them.
    ///
    /// # Why the human decision cannot widen anything
    ///
    /// A [`Choice`] carries a persistence rung and nothing else, and the
    /// effective authority is assembled here from the **petition's own**
    /// stored request: the verb set, the expiry, and the resolved rate
    /// ceiling are copied verbatim from what was petitioned. There is no
    /// argument through which a caller could ask for more, so the only
    /// dimension a decision can move is the rung -- and that is checked
    /// against [`PersistenceRung::narrows`], the same predicate
    /// [`crate::consent::PromptContent::choices`] filters the buttons with.
    /// The prompt therefore cannot draw a button this refuses, and this
    /// cannot accept a rung the prompt would not draw.
    ///
    /// Narrowing the *verbs* is not offered in the MVP: the card lists the
    /// requested verbs and the buttons choose a rung. Per-verb approval is
    /// a real want, and the machinery already carries it (the effective
    /// authority is a full [`EffectiveAuthority`], and `resolved` echoes
    /// it) -- it needs prompt affordances, not a state-machine change.
    ///
    /// `Deny` resolves `denied` with zeroed effective arguments: a clean
    /// protocol terminal on the petitioner's grant handle, which is what
    /// makes refusal a *decision the agent observes* rather than a hang. It
    /// also starts the identity's cool-down, and an approval ends its count.
    pub fn resolve_human(
        &mut self,
        petition: PetitionId,
        choice: Choice,
        now: Instant,
    ) -> Result<Resolution, HumanDecisionError> {
        let pending = self
            .pending
            .get(&petition)
            .ok_or(HumanDecisionError::NotPending)?;
        let approved = match choice {
            Choice::Deny => None,
            Choice::Allow(rung) => {
                let requested = pending.requested;
                if !rung.narrows(requested.persistence) {
                    return Err(HumanDecisionError::WouldWiden);
                }
                if !pending.is_looked_up() {
                    return Err(HumanDecisionError::NotLookedUp);
                }
                Some(EffectiveAuthority {
                    // Verbatim from the petition: the decision chooses a
                    // rung, never a wider authority (doc comment above).
                    verbs: requested.verbs,
                    persistence: rung,
                    expiry_ms: requested.expiry_ms,
                    max_event_rate: requested.max_event_rate,
                })
            }
        };
        // Loud by policy, like every other authority-changing decision: a
        // human's yes or no is the most consequential event in a session,
        // and the flight-recorder entry follows at delivery.
        tracing::info!(
            identity = %pending.identity,
            realm = %pending.realm,
            granted = approved.is_some(),
            "consent decision taken on the prompt"
        );
        let identity = pending.identity.clone();
        if approved.is_some() {
            self.refused.accepted(&identity);
        } else {
            self.refused.refused(&identity, now);
        }
        Ok(self.finish(petition, approved, Issuer::HumanConsent))
    }

    /// Consume `petition` from the pending table and build its
    /// [`Resolution`] -- the one place a decided petition stops being
    /// pending, shared by every decision path that is not admission itself.
    ///
    /// Removal is what makes "resolved fires exactly once ever" structural
    /// on this side: a petition cannot resolve twice any more than a moved
    /// value can be moved twice. Callers validate *first* and call this
    /// last, so a refused decision leaves the petition pending.
    ///
    /// # Panics
    ///
    /// Panics if `petition` is not pending. Callers reach this only after
    /// a successful lookup in the same `&mut self` borrow, so the entry
    /// cannot have gone away in between.
    fn finish(
        &mut self,
        petition: PetitionId,
        approved: Option<EffectiveAuthority>,
        issuer: Issuer,
    ) -> Resolution {
        self.settle(petition, |p| match approved {
            Some(effective) => Verdict::Granted {
                grant: ApprovedGrant {
                    identity: p.identity,
                    realm: p.realm,
                    effective,
                    pinned: effective.verbs.contains(Verb::EGRESS).then_some(p.pinned),
                    resource: p.resource,
                    issuer,
                },
            },
            None => Verdict::Declined {
                outcome: Outcome::Denied,
            },
        })
    }

    /// Take `petition` out of the pending table with this verdict:
    /// [`Self::finish`]'s other half, on the same terms.
    fn settle(
        &mut self,
        petition: PetitionId,
        verdict: impl FnOnce(PendingPetition) -> Verdict,
    ) -> Resolution {
        let p = self
            .pending
            .remove(&petition)
            .expect("caller validated the entry in this same borrow");
        Resolution {
            connection: p.connection,
            grant_wire_id: p.grant_wire_id,
            consent_wire_id: p.consent_wire_id,
            // A consent lifecycle existed (the petition pended), or the
            // policy stood in for one and announces its close (the IDL allows
            // only-closed or nothing).
            emit_closed: true,
            verdict: verdict(p),
        }
    }

    /// This identity's pending-petition count across all its connections.
    fn pending_for_identity(&self, identity: &PrincipalIdentity) -> usize {
        self.pending
            .values()
            .filter(|p| p.identity == *identity)
            .count()
    }

    /// The wire's `0 = server default, never unlimited` resolved to a
    /// concrete ceiling, which is never above [`MAX_EVENT_RATE`].
    fn resolve_rate(&self, requested: u32) -> NonZeroU32 {
        NonZeroU32::new(requested)
            .unwrap_or(self.config.default_max_event_rate)
            .min(MAX_EVENT_RATE)
    }

    /// Build-gated: pending petition ids in admission order, so a harness
    /// can name the petition it is about to decide. Deployment builds have
    /// [`Self::front_pending`] instead, which is all a prompt queue needs.
    #[cfg(any(test, feature = "scripted-consent"))]
    pub fn pending_ids(&self) -> Vec<PetitionId> {
        self.pending.keys().copied().collect()
    }

    /// The build-gated scripted-consent injector (module docs): decide one
    /// pending petition programmatically, exactly as the consent surface
    /// would. Approval validates that the decision only narrows the
    /// petitioned authority; any refusal leaves the petition pending. The
    /// returned resolution *carries* an approval rather than a row: the
    /// grant-table row is minted at delivery, not here (module docs), so a
    /// resolution the embedder can no longer deliver leaves no authority
    /// behind.
    #[cfg(any(test, feature = "scripted-consent"))]
    pub fn resolve_scripted(
        &mut self,
        petition: PetitionId,
        decision: ScriptedDecision,
    ) -> Result<Resolution, ScriptedError> {
        let pending = self
            .pending
            .get(&petition)
            .ok_or(ScriptedError::NotPending)?;
        let approved = match decision {
            ScriptedDecision::Deny => None,
            ScriptedDecision::Approve {
                verbs,
                persistence,
                expiry_ms,
            } => {
                let requested = pending.requested;
                if verbs.bits() == 0 {
                    return Err(ScriptedError::InvalidDecision(
                        "effective verb set is empty",
                    ));
                }
                if !requested.verbs.contains(verbs) {
                    return Err(ScriptedError::InvalidDecision(
                        "effective verbs outside the petitioned set",
                    ));
                }
                // The shared narrowing rule (`PersistenceRung::narrows`), not
                // a local comparison: the consent prompt decides which
                // allow-buttons to draw with the same predicate, so it can
                // never offer a rung this refuses.
                if !persistence.narrows(requested.persistence) {
                    return Err(ScriptedError::InvalidDecision(
                        "persistence rung longer-lived than petitioned",
                    ));
                }
                if requested.expiry_ms != 0 && (expiry_ms == 0 || expiry_ms > requested.expiry_ms) {
                    return Err(ScriptedError::InvalidDecision(
                        "expiry later than the petitioned bound",
                    ));
                }
                if !pending.is_looked_up() {
                    return Err(ScriptedError::InvalidDecision(
                        "the petitioned host has not been looked up",
                    ));
                }
                Some(EffectiveAuthority {
                    verbs,
                    persistence,
                    expiry_ms,
                    max_event_rate: requested.max_event_rate,
                })
            }
        };
        // Only now consume the entry: a refused decision above left the
        // petition pending, and removal there is what makes a second
        // resolution structurally impossible. Shared with the production
        // human path (`resolve_human`) so the two cannot fork -- only the
        // issuer differs, and it differs honestly.
        Ok(self.finish(petition, approved, Issuer::ScriptedConsent))
    }
}

// ---------------------------------------------------------------------------
// Tests (registry-level; the wire-level lifecycle tests live in
// `crate::principal`)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use vitrin_protocol::generated::vitrin_egress::Failure;

    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    fn identity(s: &str) -> PrincipalIdentity {
        PrincipalIdentity::parse(s).unwrap()
    }

    const DEMO: &str = "vitrin://local/agent/demo";
    const OTHER: &str = "vitrin://local/agent/other";

    fn registry(policy: ConsentPolicy) -> PetitionRegistry {
        PetitionRegistry::new(policy, PetitionConfig::default())
    }

    /// The realm registry admission consults: one configured realm under
    /// the well-known default id, exactly what a minimal `realm.toml`
    /// produces.
    fn realms() -> RealmRegistry {
        crate::realm::tests::registry_with(&[crate::realm::WELL_KNOWN_REALM_ID])
    }

    /// A wire-valid whole-realm petition for `who`, with wire ids picked by
    /// the caller (arbitrary at this level -- object rules are the
    /// connection server's).
    fn request(who: &str, connection: ConnectionId, grant_wire_id: u32) -> PetitionRequest {
        PetitionRequest {
            connection,
            identity: identity(who),
            realm_name: crate::realm::WELL_KNOWN_REALM_ID.into(),
            grant_wire_id,
            consent_wire_id: grant_wire_id + 1,
            resource: String::new(),
            seen: None,
            verbs: Verb::OBSERVE | Verb::ACTUATE_TEXT,
            expiry_ms: 0,
            max_event_rate: 0,
            persistence: WirePersistence::WhileRunning,
            flags: 0,
        }
    }

    fn expect_declined(admission: Admission, want: Outcome) -> Resolution {
        match admission {
            Admission::Resolved(res) => {
                match res.verdict {
                    Verdict::Declined { outcome } => assert_eq!(outcome, want),
                    other => panic!("expected Declined({want:?}), got {other:?}"),
                }
                assert!(
                    !res.emit_closed,
                    "admission refusals never began a consent lifecycle"
                );
                res
            }
            other => panic!("expected an immediate {want:?} resolution, got {other:?}"),
        }
    }

    #[test]
    fn policy_checks_run_in_the_documented_order() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();

        // Unknown realm wins over everything else on the same petition.
        let mut req = request(DEMO, conn, 10);
        req.realm_name = "realm-9".into();
        req.flags = 1;
        req.persistence = WirePersistence::Always;
        expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unavailable);

        // Reserved flags before rung: both set, flags is checked first --
        // but both are the same outcome, so assert each in isolation.
        let mut req = request(DEMO, conn, 20);
        req.flags = 0b1;
        expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);
        let mut req = request(DEMO, conn, 30);
        req.persistence = WirePersistence::UntilRevoked;
        expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);
        let mut req = request(DEMO, conn, 40);
        req.resource = "surface:main".into();
        expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);

        // None of the refusals entered the pending table (and admission
        // never writes the grant table at all -- rows are minted at
        // delivery).
        assert_eq!(reg.pending_total(), 0);
    }

    #[test]
    fn verbs_defined_but_unserved_resolve_unsupported_never_narrowed() {
        // D-017/D-018: a verb is on the wire so that petitioning for it is
        // an answer rather than a connection death, and this core refuses
        // the ones it does not implement. The failure this guards is the
        // silent one: accepting the bit and enforcing nothing.
        //
        // **One bit now, `observe_cursor`**: per-principal cursor delivery is
        // still M2's. The layout pair left at WS-E.1.4, `realm_launch` at
        // WS-E.1.1, `designate_file` at P2.6.6 and `egress` at P2.7.3, each
        // when the core gained the mechanism its refusal stood for. A bit
        // joins this set by itself, because `UNSERVED_VERB_BITS` is derived
        // from `Verb::VALID_MASK`, and leaves it only when somebody adds it to
        // `SERVED_VERB_BITS`.
        //
        // This is also the whole of the unserved verbs' core-side behaviour,
        // so it is asserted rather than assumed: a petition naming either bit
        // resolves `unsupported`, alone and mixed, on identical terms.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();

        let mut wire_id = 10;
        // **Derived from `UNSERVED_VERB_BITS`, not hand-listed.** This set has
        // shrunk five times and grown twice, and will move again when
        // cursor delivery lands. A
        // hand-written list would
        // keep passing while a newly appended, unclassified bit went
        // unexercised — the shape of failure this repo keeps finding, and the
        // shape this very list took when P2.6.5 and P2.7.2 each hand-listed
        // the other's bit out of existence — so the
        // loop reads the constant instead. The exact membership is pinned in
        // `consent::render`'s catalogue test, which is what forces a human to
        // classify a new bit; here the membership is only *used*.
        let unserved: Vec<Verb> = (0..32)
            .map(|shift| 1u32 << shift)
            .filter(|bit| crate::grants::UNSERVED_VERB_BITS & bit != 0)
            .map(|bit| Verb::from_bits(bit).expect("an unserved bit is a defined wire bit"))
            .collect();
        assert!(
            !unserved.is_empty(),
            "no unserved verb bits: this test would assert nothing"
        );
        for verb in unserved {
            // Alone.
            let mut req = request(DEMO, conn, wire_id);
            req.verbs = verb;
            expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);
            wire_id += 10;

            // Mixed with served verbs: refused WHOLE. Were it narrowed to
            // the served remainder, the agent would be granted `observe`
            // while believing it also holds `verb`.
            let mut req = request(DEMO, conn, wire_id);
            req.verbs = Verb::OBSERVE | verb;
            expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);
            wire_id += 10;
        }

        // The served set still admits under the same policy, so the check
        // above refuses the unserved bits and nothing else.
        let mut req = request(DEMO, conn, wire_id);
        req.verbs = Verb::OBSERVE
            | Verb::ACTUATE_POINTER
            | Verb::ACTUATE_TEXT
            | Verb::LAYOUT_ARRANGE
            | Verb::LAYOUT_FOCUS;
        let Admission::Resolved(res) = reg.admit(req, t0, &realms(), false) else {
            panic!("auto-approve must resolve a served petition");
        };
        assert!(matches!(res.verdict, Verdict::Granted { .. }));

        // No refusal entered the pending table.
        assert_eq!(reg.pending_total(), 0);
    }

    /// **Issue #350: `designate_file` is granted only where the realms'
    /// isolation holds the file to what was approved** (D-058). It is a served
    /// verb, so the test above never reaches it: what refuses it is how this
    /// session is confined, and not this build.
    #[test]
    fn designate_file_below_the_isolation_floor_resolves_unsupported_never_narrowed() {
        use crate::spawn::isolation::Isolation;
        use vitrin_realm_init::{LandlockRequest, LANDLOCK_MIN_ABI};
        assert_eq!(
            Verb::DESIGNATE_FILE.bits() & crate::grants::UNSERVED_VERB_BITS,
            0,
            "an unserved verb is refused at every isolation, and the refusals below would say \
             nothing about this one"
        );
        let t0 = t0();
        let at = |policy, isolation, landlock| {
            let applied = Applied::for_test(isolation, landlock);
            PetitionRegistry::new(policy, PetitionConfig::for_session(applied))
        };
        let ask = |reg: &mut PetitionRegistry, verbs: Verb| {
            let connection = reg.register_connection();
            let mut req = request(DEMO, connection, 10);
            req.verbs = verbs;
            reg.admit(req, t0, &realms(), false)
        };
        let (alone, mixed) = (Verb::DESIGNATE_FILE, Verb::OBSERVE | Verb::DESIGNATE_FILE);

        for policy in [ConsentPolicy::Interactive, ConsentPolicy::AutoApprove] {
            for (isolation, landlock) in [
                (Isolation::Off, LandlockRequest::Highest),
                (Isolation::Default, LandlockRequest::Off),
                (
                    Isolation::Default,
                    LandlockRequest::CappedAt(LANDLOCK_MIN_ABI - 1),
                ),
            ] {
                let mut reg = at(policy, isolation, landlock);
                expect_declined(ask(&mut reg, alone), Outcome::Unsupported);
                expect_declined(ask(&mut reg, mixed), Outcome::Unsupported);
                assert_eq!(
                    reg.pending_total(),
                    0,
                    "nobody is asked about a refused one"
                );
                // And nothing else is refused with it.
                let observe = ask(&mut reg, Verb::OBSERVE);
                assert!(
                    !matches!(
                        observe,
                        Admission::Resolved(Resolution {
                            verdict: Verdict::Declined { .. },
                            ..
                        })
                    ),
                    "--isolation={isolation} --landlock={landlock}: {observe:?}"
                );
            }
        }

        // The control: the same petitions at the shipped default.
        for verbs in [alone, mixed] {
            let mut reg = registry(ConsentPolicy::AutoApprove);
            let Admission::Resolved(res) = ask(&mut reg, verbs) else {
                panic!("auto-approve resolves it at once");
            };
            let Verdict::Granted { grant } = res.verdict else {
                panic!("the shipped default serves it, got {:?}", res.verdict);
            };
            assert_eq!(grant.effective.verbs, verbs);
        }
        let mut reg = registry(ConsentPolicy::Interactive);
        let asked = ask(&mut reg, alone);
        assert!(matches!(asked, Admission::Pending { .. }), "{asked:?}");
    }

    /// **P2.7.3: `egress` is served over one endpoint and nothing else.** Not
    /// over a realm, which would be a connection to anywhere; not over a
    /// selector that does not parse, which the IDL makes a recoverable
    /// `unsupported` and never a fatal `invalid_argument`; and not beside
    /// another verb, which a `net:` cannot narrow.
    #[test]
    fn an_egress_petition_is_served_only_over_one_endpoint_and_alone() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();
        let mut wire_id = 0;
        let mut ask = |verbs: Verb, resource: &str| {
            wire_id += 10;
            let mut req = request(DEMO, conn, wire_id);
            req.verbs = verbs;
            req.resource = resource.into();
            reg.admit(req, t0, &realms(), false)
        };

        for (resource, address) in [("net:[::1]:80", "::1"), ("net:127.0.0.1:8080", "127.0.0.1")] {
            let Admission::Resolved(res) = ask(Verb::EGRESS, resource) else {
                panic!("auto-approve resolves a petition for an address at once");
            };
            let Verdict::Granted { grant } = res.verdict else {
                panic!("`{resource}` is served, got {:?}", res.verdict);
            };
            let named: Vec<_> = grant
                .resource
                .endpoints()
                .iter()
                .map(NetSelector::to_wire)
                .collect();
            assert_eq!(named, [resource]);
            let own = pins(&[(address, &[address])]);
            assert_eq!(grant.pinned, Some(own), "an address is its own pin");
        }
        let named = ask(Verb::EGRESS, "net:example.com:443");
        assert!(matches!(named, Admission::LookingUp), "{named:?}");
        for resource in [
            "",
            "node:42",
            "surface:main",
            "net:*.example.com:443",
            "net:example.com:0",
            "net:[bad]:443",
            "net:127.1:443",
        ] {
            expect_declined(ask(Verb::EGRESS, resource), Outcome::Unsupported);
        }
        let net = "net:example.com:443";
        expect_declined(ask(Verb::EGRESS | Verb::OBSERVE, net), Outcome::Unsupported);
        expect_declined(ask(Verb::EGRESS | Verb::OBSERVE, ""), Outcome::Unsupported);
        expect_declined(ask(Verb::OBSERVE, net), Outcome::Unsupported);
    }

    fn pins(hosts: &[(&str, &[&str])]) -> HostPins {
        let mut pins = HostPins::default();
        for (host, addresses) in hosts {
            let addresses = led_to(addresses).unwrap();
            pins.pin(host, PinnedAddrs::new(&addresses).unwrap());
        }
        pins
    }

    fn led_to(addresses: &[&str]) -> Lookup {
        Ok(addresses.iter().map(|ip| ip.parse().unwrap()).collect())
    }

    fn for_a_name(who: &str, connection: ConnectionId, grant_wire_id: u32) -> PetitionRequest {
        PetitionRequest {
            resource: "net:example.com:443".into(),
            seen: None,
            verbs: Verb::EGRESS,
            ..request(who, connection, grant_wire_id)
        }
    }

    /// Issue #198: "during petition resolution, before the consent card is
    /// drawn, so the card can name the addresses and the pin is what was
    /// approved".
    #[test]
    fn a_petition_for_a_name_is_shown_and_approved_with_its_addresses_or_not_at_all() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let admission = reg.admit(for_a_name(DEMO, conn, 10), t0, &realms(), false);
        let Admission::Pending { petition } = admission else {
            panic!("it waits for a human, got {admission:?}");
        };
        let waiting = (petition, identity(DEMO), vec!["example.com".to_owned()]);
        assert_eq!(reg.to_look_up(), [waiting]);
        // Nothing to show yet, and nothing that could be approved unseen. A
        // petition behind it is not held up.
        assert!(reg.prompt_content(petition).is_none());
        let allow = Choice::Allow(PersistenceRung::Once);
        let early = reg.resolve_human(petition, allow, t0).unwrap_err();
        assert_eq!(early, HumanDecisionError::NotLookedUp);
        let approve = ScriptedDecision::Approve {
            verbs: Verb::EGRESS,
            persistence: PersistenceRung::Once,
            expiry_ms: 0,
        };
        assert!(reg.resolve_scripted(petition, approve).is_err());
        assert_eq!(reg.next_to_show(t0), None);
        let behind = reg.admit(request(OTHER, conn, 20), t0, &realms(), false);
        let Admission::Pending { petition: behind } = behind else {
            panic!("it waits for a human, got {behind:?}");
        };
        assert_eq!(reg.next_to_show(t0), Some(behind));

        let mut look_up = |addresses: &[&str]| {
            let found = led_to(addresses);
            reg.looked_up(petition, "example.com", &found).is_none()
        };
        assert!(look_up(&["192.0.2.1", "192.0.2.2"]), "now the human's");
        // Looked up once: a later answer changes nothing.
        assert!(look_up(&["192.0.2.3"]));
        assert_eq!(reg.to_look_up(), []);
        assert_eq!(reg.next_to_show(t0), Some(petition));
        let shown = reg.prompt_content(petition).unwrap().pinned;
        let both = pins(&[("example.com", &["192.0.2.1", "192.0.2.2"])]);
        assert_eq!(shown, both);
        let resolution = reg.resolve_human(petition, allow, t0).unwrap();
        let Verdict::Granted { grant } = resolution.verdict else {
            panic!("allowed, got {:?}", resolution.verdict);
        };
        assert_eq!(
            grant.pinned,
            Some(shown),
            "what was shown is what is granted"
        );
    }

    #[test]
    fn a_petition_for_a_name_with_no_address_is_unavailable_under_every_policy() {
        let t0 = t0();
        for policy in [ConsentPolicy::Interactive, ConsentPolicy::AutoApprove] {
            let mut reg = registry(policy);
            let conn = reg.register_connection();
            reg.admit(for_a_name(DEMO, conn, 10), t0, &realms(), false);
            let (petition, ..) = reg.to_look_up()[0];
            let nowhere = Err(Failure::ResolutionFailed);
            let resolution = reg.looked_up(petition, "example.com", &nowhere);
            let resolution = resolution.expect("the end of it");
            assert!(
                matches!(
                    resolution.verdict,
                    Verdict::Declined {
                        outcome: Outcome::Unavailable
                    }
                ),
                "{policy:?}: {:?}",
                resolution.verdict
            );
            assert_eq!(reg.pending_ids(), []);
        }
    }

    /// Auto-approve approves the addresses too, and not before it has them. A
    /// petition that is refused, or whose principal leaves, needs none.
    #[test]
    fn auto_approve_grants_a_name_when_it_has_been_looked_up() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();
        for grant_wire_id in [10, 20] {
            let admission = reg.admit(for_a_name(DEMO, conn, grant_wire_id), t0, &realms(), false);
            assert!(matches!(admission, Admission::LookingUp), "{admission:?}");
        }
        let [(first, ..), (second, ..)] = reg.to_look_up()[..] else {
            panic!("both wait");
        };
        let found = led_to(&["192.0.2.1"]);
        let resolution = reg.looked_up(first, "example.com", &found);
        let resolution = resolution.expect("granted by policy");
        let Verdict::Granted { grant } = resolution.verdict else {
            panic!("granted, got {:?}", resolution.verdict);
        };
        assert_eq!(grant.pinned, Some(pins(&[("example.com", &["192.0.2.1"])])));
        assert_eq!(grant.issuer, Issuer::AutoApprovePolicy);
        reg.withdraw_connection(conn, t0);
        assert!(reg.looked_up(second, "example.com", &found).is_none());
    }

    /// **P2.7.5: a template is a way to ask for `egress`, on `net:`'s own
    /// terms** (issue #199). One petition, one card with every endpoint on it,
    /// and the same two rungs: a durable one is refused before the template is
    /// looked at, so no configuration is a way round it.
    #[test]
    fn a_template_petition_is_one_card_with_the_whole_list() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let mut realms = realms();
        let hosts = ["a.test:443", "b.test:80"];
        crate::realm::tests::give_egress_template(&mut realms, "browsing", &hosts);
        let mut wire_id = 0;
        let mut ask = |verbs: Verb, resource: &str, persistence| {
            wire_id += 10;
            let mut req = request(DEMO, conn, wire_id);
            req.verbs = verbs;
            req.resource = resource.into();
            req.persistence = persistence;
            reg.admit(req, t0, &realms, false)
        };

        let named = "egress_template:browsing";
        for rung in [WirePersistence::UntilRevoked, WirePersistence::Always] {
            expect_declined(ask(Verb::EGRESS, named, rung), Outcome::Unsupported);
        }
        let running = WirePersistence::WhileRunning;
        for resource in [
            "egress_template:",
            "egress_template:absent",
            "egress_template:Browsing",
            "browsing",
            "net:browsing",
        ] {
            expect_declined(ask(Verb::EGRESS, resource, running), Outcome::Unsupported);
        }
        for verbs in [Verb::OBSERVE, Verb::EGRESS | Verb::OBSERVE] {
            expect_declined(ask(verbs, named, running), Outcome::Unsupported);
        }

        let Admission::Pending { petition } = ask(Verb::EGRESS, named, running) else {
            panic!("a template is never an approval");
        };
        assert_eq!(reg.pending_total(), 1, "one card for the whole list");
        for (host, address) in [("a.test", "192.0.2.1"), ("b.test", "192.0.2.2")] {
            assert!(reg.prompt_content(petition).is_none(), "and not before all");
            let more = reg.looked_up(petition, host, &led_to(&[address]));
            assert!(more.is_none());
        }
        let card = reg.prompt_content(petition).unwrap();
        let shown: Vec<_> = card.endpoints.iter().map(NetSelector::host_port).collect();
        assert_eq!(shown, hosts);
        let rungs = [PersistenceRung::Once, PersistenceRung::WhileRunning].map(Choice::Allow);
        assert_eq!(card.choices(), [rungs[0], rungs[1], Choice::Deny]);
        let resolution = reg.resolve_human(petition, rungs[0], t0).unwrap();
        let Verdict::Granted { grant } = resolution.verdict else {
            panic!("the human allowed it");
        };
        let granted: Vec<_> = grant
            .resource
            .endpoints()
            .iter()
            .map(NetSelector::host_port)
            .collect();
        assert_eq!(granted, hosts);
        let each = pins(&[("a.test", &["192.0.2.1"]), ("b.test", &["192.0.2.2"])]);
        assert_eq!(grant.pinned, Some(each), "each host has its own addresses");
    }

    /// Every host of a template is looked up, each once however many ports it
    /// has and an address not at all, and one that leads nowhere is the end of
    /// the petition.
    #[test]
    fn a_template_waits_for_every_name_on_its_list() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();
        let mut realms = realms();
        let hosts = ["a.test:443", "a.test:80", "192.0.2.9:443", "b.test:443"];
        crate::realm::tests::give_egress_template(&mut realms, "list", &hosts);
        let ask = |reg: &mut PetitionRegistry, wire_id| {
            let mut req = request(DEMO, conn, wire_id);
            req.verbs = Verb::EGRESS;
            req.resource = "egress_template:list".into();
            let admission = reg.admit(req, t0, &realms, false);
            assert!(matches!(admission, Admission::LookingUp), "{admission:?}");
            let (petition, _, waits_for) = reg.to_look_up().remove(0);
            assert_eq!(waits_for, ["a.test", "b.test"]);
            petition
        };
        let found = led_to(&["192.0.2.1"]);

        let first = ask(&mut reg, 10);
        assert!(reg.looked_up(first, "a.test", &found).is_none());
        assert_eq!(reg.to_look_up()[0].2, ["b.test"]);
        assert!(reg.looked_up(first, "c.test", &found).is_none());
        let granted = reg
            .looked_up(first, "b.test", &found)
            .expect("the last one");
        let Verdict::Granted { grant } = granted.verdict else {
            panic!("granted, got {:?}", granted.verdict);
        };
        let one: &[&str] = &["192.0.2.1"];
        let nine: &[&str] = &["192.0.2.9"];
        let all = pins(&[("a.test", one), ("b.test", one), ("192.0.2.9", nine)]);
        assert_eq!(grant.pinned, Some(all));

        let second = ask(&mut reg, 20);
        let nowhere = Err(Failure::ResolutionFailed);
        let ended = reg.looked_up(second, "b.test", &nowhere).expect("the end");
        let outcome = Outcome::Unavailable;
        assert!(matches!(ended.verdict, Verdict::Declined { outcome: o } if o == outcome));
        assert!(reg.looked_up(second, "a.test", &found).is_none());
    }

    /// **P2.2.6: `node:` is served, and only as narrow as it reads.** A
    /// `node:` petition for the verbs a node can scope is granted and its row
    /// holds the selector the petition named; one that also names a verb a
    /// node cannot scope, a malformed id, or any other prefix resolves
    /// `unsupported` whole, never narrowed and never widened.
    #[test]
    fn a_node_petition_is_served_only_for_the_verbs_a_node_can_scope() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();
        let slot = crate::semantic::TreeSlot::default();
        let node = slot.target(NodeSelector::parse("node:42").unwrap());

        for verbs in [
            Verb::OBSERVE,
            Verb::ACTUATE_POINTER | Verb::ACTUATE_TEXT,
            Verb::OBSERVE | Verb::ACTUATE_POINTER | Verb::ACTUATE_TEXT,
        ] {
            let mut req = request(DEMO, conn, 10);
            req.verbs = verbs;
            req.resource = "node:42".into();
            let Admission::Resolved(res) = reg.admit(req, t0, &realms(), false) else {
                panic!("auto-approve resolves a served petition at once");
            };
            let Verdict::Granted { grant } = res.verdict else {
                panic!(
                    "a node: petition for {verbs:?} is served, got {:?}",
                    res.verdict
                );
            };
            assert_eq!(grant.resource, ResourceRef::Node(node));
            let mut grants = GrantTable::new();
            let row = grant.insert_row(&mut grants, t0).unwrap();
            let (row, _) = grants.get(row, t0).unwrap();
            assert_eq!(
                row.resource_ref,
                ResourceRef::Node(node),
                "the row holds what was named"
            );
        }

        // A verb a node cannot scope, beside the ones it can: refused whole.
        for extra in [
            Verb::LAYOUT_ARRANGE,
            Verb::LAYOUT_FOCUS,
            Verb::REALM_LAUNCH,
            Verb::DESIGNATE_FILE,
            Verb::EGRESS,
            Verb::OBSERVE_CURSOR,
        ] {
            let mut req = request(DEMO, conn, 20);
            req.verbs = Verb::OBSERVE | extra;
            req.resource = "node:42".into();
            expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);
        }

        // Selectors that are not a served `node:`: refused, never read as
        // the whole realm and never as a nearby id.
        for selector in [
            "node:",
            "node:0",
            "node:042",
            "node:+42",
            "node:-1",
            "node: 42",
            "node:42 ",
            "node:4294967296",
            "node:42,43",
            "node:0x2a",
            "NODE:42",
            "surface:main",
            "file:",
            "dir:",
            "node",
        ] {
            let mut req = request(DEMO, conn, 30);
            req.resource = selector.into();
            expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Unsupported);
        }

        // The empty selector is still the whole realm.
        let req = request(DEMO, conn, 40);
        let Admission::Resolved(res) = reg.admit(req, t0, &realms(), false) else {
            panic!("auto-approve resolves a served petition at once");
        };
        let Verdict::Granted { grant } = res.verdict else {
            panic!("a whole-realm petition is served");
        };
        assert_eq!(grant.resource, ResourceRef::WholeRealm);
    }

    #[test]
    fn admission_resolves_the_realm_name_against_the_registry() {
        // P1.5.1: the `unavailable` judgement is a registry lookup, not a
        // comparison against a well-known constant. A registry that serves
        // only "kiosk" admits "kiosk" and refuses "realm-0" -- the exact
        // inversion a hardcode could not produce.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let realms = crate::realm::tests::registry_with(&["kiosk"]);

        let mut req = request(DEMO, conn, 10);
        req.realm_name = "kiosk".into();
        let Admission::Pending { .. } = reg.admit(req, t0, &realms, false) else {
            panic!("a configured realm must admit petitions");
        };

        let mut req = request(DEMO, conn, 20);
        req.realm_name = crate::realm::WELL_KNOWN_REALM_ID.into();
        expect_declined(reg.admit(req, t0, &realms, false), Outcome::Unavailable);

        // An empty registry is the vacant case the IDL folds into the same
        // answer: every name resolves unavailable, none is distinguishable.
        let empty = crate::realm::tests::registry_with(&[]);
        let mut req = request(DEMO, conn, 30);
        req.realm_name = "kiosk".into();
        expect_declined(reg.admit(req, t0, &empty, false), Outcome::Unavailable);
        assert_eq!(reg.pending_total(), 1, "only the kiosk petition pended");
    }

    #[test]
    fn a_granted_petition_states_the_registrys_realm_id_on_its_row() {
        // The realm a grant attaches to is the registry's id, not a
        // constant: `realm:<id>` is the MVP's whole-realm grant scope.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();
        let realms = crate::realm::tests::registry_with(&["kiosk"]);
        let mut req = request(DEMO, conn, 10);
        req.realm_name = "kiosk".into();

        let Admission::Resolved(res) = reg.admit(req, t0, &realms, false) else {
            panic!("auto-approve resolves immediately");
        };
        let Verdict::Granted { grant } = res.verdict else {
            panic!("auto-approve grants");
        };
        assert_eq!(grant.realm, RealmId::new("kiosk"));
        let mut grants = GrantTable::new();
        let row = grant.insert_row(&mut grants, t0).unwrap();
        assert_eq!(
            grants.get(row, t0).unwrap().0.realm_id,
            RealmId::new("kiosk")
        );
    }

    #[test]
    fn the_global_prompt_ceiling_refuses_busy_across_identities() {
        // The per-identity cap (4) never binds here; the global ceiling
        // (16) does: 4 identities x 4 pending fill it, and a fifth
        // identity's first petition -- which its own cap would admit --
        // resolves busy.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        for who in 0..4 {
            for i in 0..4 {
                let req = request(&format!("vitrin://local/agent/a{who}"), conn, 100 * who + i);
                assert!(matches!(
                    reg.admit(req, t0, &realms(), false),
                    Admission::Pending { .. }
                ));
            }
        }
        assert_eq!(reg.pending_total(), 16);
        let req = request("vitrin://local/agent/fifth", conn, 900);
        expect_declined(reg.admit(req, t0, &realms(), false), Outcome::Busy);
    }

    #[test]
    fn prompt_up_tracks_shown_not_queued_and_ends_with_the_petition() {
        // The consent_held mapping (module docs): only a SHOWN prompt
        // holds, keyed by identity across connections, and the hold ends
        // when the petition leaves the pending table.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn_a = reg.register_connection();
        let conn_b = reg.register_connection();

        let Admission::Pending { petition } =
            reg.admit(request(DEMO, conn_a, 10), t0, &realms(), false)
        else {
            panic!("interactive petition must pend");
        };
        // Queued is not up: nothing is on screen yet.
        assert!(!reg.prompt_up_for(&identity(DEMO)));

        assert!(reg.mark_prompt_shown(petition));
        assert!(reg.prompt_up_for(&identity(DEMO)));
        // Identity-keyed: another identity is unaffected, and the same
        // identity is held regardless of which connection asks.
        assert!(!reg.prompt_up_for(&identity("vitrin://local/agent/other")));

        // Resolution removes the entry: the prompt is down.
        let resolution = reg
            .resolve_scripted(petition, ScriptedDecision::Deny)
            .unwrap();
        assert_eq!(resolution.connection, conn_a);
        assert!(!reg.prompt_up_for(&identity(DEMO)));

        // Withdrawal ends the hold the same way (the prompt disappears
        // with the petitioner), and a gone petition cannot be marked.
        let Admission::Pending { petition } =
            reg.admit(request(DEMO, conn_b, 10), t0, &realms(), false)
        else {
            panic!("interactive petition must pend");
        };
        assert!(reg.mark_prompt_shown(petition));
        assert!(reg.prompt_up_for(&identity(DEMO)));
        assert_eq!(reg.withdraw_connection(conn_b, t0), 1);
        assert!(!reg.prompt_up_for(&identity(DEMO)));
        assert!(!reg.mark_prompt_shown(petition));
    }

    #[test]
    fn hiding_a_prompt_ends_the_hold_without_resolving_the_petition() {
        // The matched counterpart of `mark_prompt_shown` (module docs).
        // Taking a card off screen while its petition is still pending
        // returns that petition to `queued`, so `consent_held` must stop
        // holding -- otherwise the queue-advance path (`lower` then
        // `raise`) refuses the first principal's actuations for a prompt
        // nobody can see, until the consent timeout.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let Admission::Pending { petition } =
            reg.admit(request(DEMO, conn, 10), t0, &realms(), false)
        else {
            panic!("interactive petition must pend");
        };

        assert!(reg.mark_prompt_shown(petition));
        assert!(reg.prompt_up_for(&identity(DEMO)));
        assert!(reg.mark_prompt_hidden(petition));
        assert!(
            !reg.prompt_up_for(&identity(DEMO)),
            "a hidden prompt is not up"
        );
        // The petition itself is untouched: still pending, still
        // answerable, still on its original deadline.
        assert_eq!(reg.pending_total(), 1);
        assert!(reg.prompt_content(petition).is_some());
        assert_eq!(
            reg.pending_deadline(petition),
            Some(t0 + PetitionConfig::default().consent_timeout)
        );

        // Re-raising the same petition holds again -- the flag is a state,
        // not a one-shot.
        assert!(reg.mark_prompt_shown(petition));
        assert!(reg.prompt_up_for(&identity(DEMO)));

        // And a petition that already left the table reports `false`
        // rather than pretending: the entry that carried the flag is gone.
        reg.resolve_scripted(petition, ScriptedDecision::Deny)
            .unwrap();
        assert!(!reg.mark_prompt_hidden(petition));
        assert_eq!(reg.pending_deadline(petition), None);
    }

    #[test]
    fn the_front_of_the_queue_is_the_earliest_admitted_petition() {
        // Prompt selection is FIFO by admission (module docs). Pinned
        // because the alternative -- an embedder-side shadow queue -- is
        // how the order the human sees drifts from the order the core
        // admitted, and because `front_pending` must stay ungated: it is
        // the ONLY way a deployment build can enumerate the table.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        assert_eq!(reg.front_pending(), None);

        let mut admitted = Vec::new();
        for i in 0..3 {
            let Admission::Pending { petition } =
                reg.admit(request(DEMO, conn, 10 + i), t0, &realms(), false)
            else {
                panic!("interactive petition must pend");
            };
            admitted.push(petition);
        }
        assert_eq!(reg.front_pending(), Some(admitted[0]));

        // Serving the front advances the queue in admission order, and the
        // order does not depend on which petition was shown.
        reg.resolve_scripted(admitted[0], ScriptedDecision::Deny)
            .unwrap();
        assert_eq!(reg.front_pending(), Some(admitted[1]));
        reg.resolve_scripted(admitted[1], ScriptedDecision::Deny)
            .unwrap();
        assert_eq!(reg.front_pending(), Some(admitted[2]));
        reg.resolve_scripted(admitted[2], ScriptedDecision::Deny)
            .unwrap();
        assert_eq!(reg.front_pending(), None);
    }

    /// **The card names the program a `realm_launch` approval would start,
    /// and only then** (WS-E.1.1, issue #207).
    ///
    /// Resolved here, at admission, from the same registry lookup that
    /// decided the realm exists — so the renderer never gains a second route
    /// from configuration to the screen, and a petition that does not ask to
    /// launch carries no program at all.
    #[test]
    fn only_a_launch_petition_carries_its_templates_command_to_the_prompt() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let realms =
            crate::realm::tests::registry_of(vec![crate::realm::tests::template_with_spawn(
                "kiosk",
                std::path::Path::new("/usr/bin/kiosk-browser"),
                &[],
            )]);

        let mut req = request(DEMO, conn, 10);
        req.realm_name = "kiosk".into();
        req.verbs = Verb::OBSERVE | Verb::REALM_LAUNCH;
        let Admission::Pending { petition } = reg.admit(req, t0, &realms, false) else {
            panic!("interactive petition must pend");
        };
        let prompt = reg.prompt_content(petition).expect("pending");
        assert_eq!(
            prompt
                .command
                .as_ref()
                .map(|c| c.as_path().display().to_string()),
            Some("/usr/bin/kiosk-browser".to_string()),
            "a launch prompt must name the program it would start"
        );

        // The same realm, without the verb: no program travels. A card that
        // named one anyway would be showing the human a fact they are not
        // being asked about.
        let mut req = request(DEMO, conn, 20);
        req.realm_name = "kiosk".into();
        req.verbs = Verb::OBSERVE;
        let Admission::Pending { petition } = reg.admit(req, t0, &realms, false) else {
            panic!("interactive petition must pend");
        };
        assert!(reg
            .prompt_content(petition)
            .expect("pending")
            .command
            .is_none());
    }

    #[test]
    fn prompt_content_comes_from_the_pending_petition_and_dies_with_it() {
        // P1.7.1: the consent renderer's only source of content. Three
        // things are pinned here because the prompt's integrity rests on
        // them.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let realms = crate::realm::tests::registry_with(&["kiosk"]);

        let mut req = request(DEMO, conn, 10);
        // The client names the realm "kiosk"; what the prompt shows must be
        // the REGISTRY's id, resolved from realm.toml -- the requested name
        // is never stored, so no client string can reach a screen.
        req.realm_name = "kiosk".into();
        req.verbs = Verb::OBSERVE;
        req.expiry_ms = 30_000;
        req.persistence = WirePersistence::Once;
        let Admission::Pending { petition } = reg.admit(req, t0, &realms, false) else {
            panic!("interactive petition must pend");
        };

        // 1. Every field is the petition's own, verbatim.
        let prompt = reg
            .prompt_content(petition)
            .expect("the petition is pending");
        assert_eq!(prompt.principal, identity(DEMO));
        assert_eq!(prompt.realm, RealmId::new("kiosk"));
        assert_eq!(prompt.verbs, Verb::OBSERVE);
        assert_eq!(prompt.persistence, PersistenceRung::Once);
        assert_eq!(prompt.expiry_ms, 30_000);

        // 2. The choices offered are the ones this petition can legally
        //    resolve to -- the registry's own narrowing rule decides, so the
        //    prompt cannot offer a button `resolve_scripted` would refuse.
        for choice in prompt.choices() {
            let crate::consent::Choice::Allow(rung) = choice else {
                continue;
            };
            assert!(
                reg.resolve_scripted(
                    petition,
                    ScriptedDecision::Approve {
                        verbs: prompt.verbs,
                        persistence: rung,
                        expiry_ms: prompt.expiry_ms,
                    },
                )
                .is_ok(),
                "the prompt offered {rung:?}, which this petition refuses"
            );
            // Re-admit for the next iteration: resolving consumed it.
            let mut again = request(DEMO, conn, 10);
            again.realm_name = "kiosk".into();
            again.persistence = WirePersistence::Once;
            let Admission::Pending { .. } = reg.admit(again, t0, &realms, false) else {
                panic!("re-admission must pend");
            };
        }

        // 3. A petition that is no longer pending has no prompt at all --
        //    the same exactly-once property removal gives every other
        //    consumer, so a decided petition cannot be re-rendered.
        let pending = reg.pending_ids();
        for id in &pending {
            reg.resolve_scripted(*id, ScriptedDecision::Deny).unwrap();
            assert!(reg.prompt_content(*id).is_none());
        }
        assert!(reg.prompt_content(PetitionId(u64::MAX)).is_none());
    }

    /// The card and the row carry the same ceiling, and no petition gets one
    /// above the core's own (GHSA-qjrr-fvr4-g8hc).
    #[test]
    fn the_event_rate_is_bounded_and_shown() {
        for (asked, effective) in [(0, 20), (5, 5), (1000, 1000), (u32::MAX, 1000)] {
            let mut reg = registry(ConsentPolicy::Interactive);
            let conn = reg.register_connection();
            let realms = crate::realm::tests::registry_with(&["kiosk"]);
            let mut req = request(DEMO, conn, 10);
            req.realm_name = "kiosk".into();
            req.max_event_rate = asked;
            let Admission::Pending { petition } = reg.admit(req, t0(), &realms, false) else {
                panic!("interactive petition must pend");
            };
            let shown = reg.prompt_content(petition).expect("pending");
            assert_eq!(shown.max_event_rate.get(), effective, "asked for {asked}");
        }
    }

    #[test]
    fn scripted_approval_must_not_widen_the_petition() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();

        // Petition: observe|text, while_running, bounded to 60s.
        let mut req = request(DEMO, conn, 10);
        req.expiry_ms = 60_000;
        let Admission::Pending { petition } = reg.admit(req, t0, &realms(), false) else {
            panic!("interactive petition must pend");
        };

        let widenings: [(ScriptedDecision, &str); 4] = [
            (
                ScriptedDecision::Approve {
                    verbs: Verb::ACTUATE_POINTER,
                    persistence: PersistenceRung::WhileRunning,
                    expiry_ms: 60_000,
                },
                "verbs outside the petitioned set",
            ),
            (
                ScriptedDecision::Approve {
                    verbs: Verb::default(),
                    persistence: PersistenceRung::WhileRunning,
                    expiry_ms: 60_000,
                },
                "empty effective verb set",
            ),
            (
                ScriptedDecision::Approve {
                    verbs: Verb::OBSERVE,
                    persistence: PersistenceRung::WhileRunning,
                    expiry_ms: 90_000,
                },
                "expiry above the petitioned bound",
            ),
            (
                ScriptedDecision::Approve {
                    verbs: Verb::OBSERVE,
                    persistence: PersistenceRung::WhileRunning,
                    expiry_ms: 0,
                },
                "unbounding a bounded petition",
            ),
        ];
        for (decision, label) in widenings {
            assert!(
                matches!(
                    reg.resolve_scripted(petition, decision),
                    Err(ScriptedError::InvalidDecision(_))
                ),
                "{label}: a widening decision must be refused"
            );
            // Fail-closed: the petition is still pending.
            assert_eq!(reg.pending_ids(), vec![petition], "{label}");
        }

        // A once-rung petition cannot be approved while_running.
        let mut once = request(DEMO, conn, 20);
        once.persistence = WirePersistence::Once;
        let Admission::Pending { petition: once_pet } = reg.admit(once, t0, &realms(), false)
        else {
            panic!("interactive petition must pend");
        };
        assert!(matches!(
            reg.resolve_scripted(
                once_pet,
                ScriptedDecision::Approve {
                    verbs: Verb::OBSERVE,
                    persistence: PersistenceRung::WhileRunning,
                    expiry_ms: 0,
                },
            ),
            Err(ScriptedError::InvalidDecision(_))
        ));

        // And a valid narrowing (fewer verbs, shorter rung, tighter
        // expiry) resolves granted with exactly that effective shape --
        // and the delivery-time insert states the same shape on the row.
        let res = reg
            .resolve_scripted(
                petition,
                ScriptedDecision::Approve {
                    verbs: Verb::OBSERVE,
                    persistence: PersistenceRung::Once,
                    expiry_ms: 30_000,
                },
            )
            .unwrap();
        let Verdict::Granted { grant } = res.verdict else {
            panic!("expected a granted verdict");
        };
        assert_eq!(grant.effective.verbs, Verb::OBSERVE);
        assert_eq!(grant.effective.persistence, PersistenceRung::Once);
        assert_eq!(grant.effective.expiry_ms, 30_000);
        assert_eq!(grant.issuer, Issuer::ScriptedConsent);
        let mut grants = GrantTable::new();
        let row = grant.insert_row(&mut grants, t0).unwrap();
        let (grant_row, _) = grants.get(row, t0).unwrap();
        assert_eq!(grant_row.verbs, Verb::OBSERVE);
        assert_eq!(grant_row.persistence, PersistenceRung::Once);
        assert_eq!(
            grant_row.constraints.expiry,
            Some(Duration::from_millis(30_000))
        );
    }

    #[test]
    fn a_human_approval_grants_exactly_the_petitioned_authority_at_the_chosen_rung() {
        // The production consent path (P1.7.2): a `Choice` carries only a
        // rung, and everything else on the resulting row is the petition's
        // own request, verbatim. Recorded as `human_consent`, never as the
        // scripted stand-in.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let mut req = request(DEMO, conn, 10);
        req.expiry_ms = 60_000;
        req.max_event_rate = 7;
        let Admission::Pending { petition } = reg.admit(req, t0, &realms(), false) else {
            panic!("interactive petition must pend");
        };

        let res = reg
            .resolve_human(petition, Choice::Allow(PersistenceRung::Once), t0)
            .expect("the petition is pending");
        assert_eq!(res.connection, conn);
        assert!(res.emit_closed, "a prompt lifecycle existed");
        let Verdict::Granted { grant } = res.verdict else {
            panic!("Allow grants");
        };
        assert_eq!(grant.effective.verbs, Verb::OBSERVE | Verb::ACTUATE_TEXT);
        assert_eq!(grant.effective.persistence, PersistenceRung::Once);
        assert_eq!(grant.effective.expiry_ms, 60_000);
        assert_eq!(grant.effective.max_event_rate.get(), 7);
        assert_eq!(grant.issuer, Issuer::HumanConsent);

        // The row the delivery step mints states the same shape.
        let mut grants = GrantTable::new();
        let row = grant.insert_row(&mut grants, t0).unwrap();
        let (grant_row, _) = grants.get(row, t0).unwrap();
        assert_eq!(grant_row.persistence, PersistenceRung::Once);
        assert_eq!(grant_row.issuer, Issuer::HumanConsent);
    }

    #[test]
    fn a_human_denial_is_a_clean_declined_resolution() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let Admission::Pending { petition } =
            reg.admit(request(DEMO, conn, 10), t0, &realms(), false)
        else {
            panic!("interactive petition must pend");
        };
        let res = reg
            .resolve_human(petition, Choice::Deny, t0)
            .expect("the petition is pending");
        assert!(matches!(
            res.verdict,
            Verdict::Declined {
                outcome: Outcome::Denied
            }
        ));
        assert!(res.emit_closed);
        assert_eq!(reg.pending_total(), 0, "the decision consumed the petition");
    }

    #[test]
    fn a_human_decision_resolves_exactly_once_and_cannot_widen() {
        // Two fail-closed guards on the production path. The widening one
        // is unreachable through the prompt (it only draws rungs that
        // narrow) and exists precisely so a UI bug cannot become an
        // authority bug.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let mut once = request(DEMO, conn, 10);
        once.persistence = WirePersistence::Once;
        let Admission::Pending { petition } = reg.admit(once, t0, &realms(), false) else {
            panic!("interactive petition must pend");
        };

        // A `once` petition cannot be approved `while_running`...
        assert_eq!(
            reg.resolve_human(petition, Choice::Allow(PersistenceRung::WhileRunning), t0)
                .err(),
            Some(HumanDecisionError::WouldWiden)
        );
        // ...and the refusal left it pending, so the human can still answer.
        assert_eq!(reg.pending_ids(), vec![petition]);
        assert!(reg
            .resolve_human(petition, Choice::Allow(PersistenceRung::Once), t0)
            .is_ok());

        // Exactly once: a second decision on the same petition -- a click
        // that raced a timeout, a decision drained twice -- finds nothing.
        assert_eq!(
            reg.resolve_human(petition, Choice::Deny, t0).err(),
            Some(HumanDecisionError::NotPending)
        );
        assert_eq!(
            reg.resolve_human(PetitionId(u64::MAX), Choice::Deny, t0)
                .err(),
            Some(HumanDecisionError::NotPending)
        );
    }

    #[test]
    fn the_prompt_can_only_offer_rungs_the_human_path_accepts() {
        // The shared-predicate property, stated across the two modules that
        // must agree: every button `PromptContent::choices` draws is a
        // decision `resolve_human` accepts, for every representable rung.
        let t0 = t0();
        for requested in PersistenceRung::ALL {
            let mut reg = registry(ConsentPolicy::Interactive);
            let conn = reg.register_connection();
            for choice in {
                let mut req = request(DEMO, conn, 10);
                req.persistence = WirePersistence::from(requested);
                let Admission::Pending { petition } = reg.admit(req, t0, &realms(), false) else {
                    panic!("interactive petition must pend");
                };
                reg.prompt_content(petition).expect("pending").choices()
            } {
                let mut req = request(DEMO, conn, 20);
                req.persistence = WirePersistence::from(requested);
                let Admission::Pending { petition } = reg.admit(req, t0, &realms(), false) else {
                    panic!("interactive petition must pend");
                };
                assert!(
                    reg.resolve_human(petition, choice, t0).is_ok(),
                    "the prompt offered {choice:?} on a {requested:?} petition, \
                     which the consent path refuses"
                );
            }
        }
    }

    #[test]
    fn pending_route_names_the_petitioner_and_dies_with_the_petition() {
        // Where `vitrin_consent.state(shown)` is sent -- and the reason the
        // IDL's "every state precedes resolved" holds structurally: once a
        // petition is resolved there is no route to send a state on.
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let conn = reg.register_connection();
        let Admission::Pending { petition } =
            reg.admit(request(DEMO, conn, 10), t0, &realms(), false)
        else {
            panic!("interactive petition must pend");
        };
        assert_eq!(
            reg.pending_route(petition),
            Some(PromptRoute {
                connection: conn,
                consent_wire_id: 11,
            })
        );
        reg.resolve_human(petition, Choice::Deny, t0).unwrap();
        assert_eq!(reg.pending_route(petition), None);
    }

    /// Put `who`'s next card up at `at`, or `None` when it is answered `busy`.
    fn card_up(reg: &mut PetitionRegistry, who: &str, at: Instant) -> Option<PetitionId> {
        let conn = reg.register_connection();
        match reg.admit(request(who, conn, 10), at, &realms(), false) {
            Admission::Pending { petition } => {
                assert_eq!(reg.next_to_show(at), Some(petition));
                assert!(reg.mark_prompt_shown(petition));
                Some(petition)
            }
            Admission::LookingUp => panic!("a whole-realm petition has no host"),
            Admission::Resolved(res) => {
                assert!(matches!(
                    res.verdict,
                    Verdict::Declined {
                        outcome: Outcome::Busy
                    }
                ));
                None
            }
        }
    }

    /// A registry in which `DEMO` has used up its free refusal.
    fn refused_once(at: Instant) -> PetitionRegistry {
        let mut reg = registry(ConsentPolicy::Interactive);
        let card = card_up(&mut reg, DEMO, at).unwrap();
        reg.resolve_human(card, Choice::Deny, at).unwrap();
        reg
    }

    /// GHSA-grcc-x9f6-j95q: each refused card in a row doubles the wait, up to
    /// the longest; an approval or a long quiet time starts it over.
    #[test]
    fn refused_cards_cost_an_identity_a_growing_wait() {
        let mut reg = registry(ConsentPolicy::Interactive);
        let mut at = t0();
        for wait in [0, 5, 10, 20, 40, 80, 160, 320, 600, 600] {
            let wait = Duration::from_secs(wait);
            let card = card_up(&mut reg, DEMO, at).expect("the wait is over");
            reg.resolve_human(card, Choice::Deny, at).unwrap();
            if !wait.is_zero() {
                let almost = at + wait - Duration::from_millis(1);
                assert_eq!(card_up(&mut reg, DEMO, almost), None, "{wait:?}");
            }
            at += wait;
        }
        // Another identity never waited.
        let other = card_up(&mut reg, OTHER, at).unwrap();
        reg.resolve_human(other, Choice::Deny, at).unwrap();

        let card = card_up(&mut reg, DEMO, at).unwrap();
        reg.resolve_human(card, Choice::Allow(PersistenceRung::Once), at)
            .unwrap();
        for quiet in [Duration::ZERO, COOL_DOWN_FORGOTTEN] {
            at += quiet;
            let card = card_up(&mut reg, DEMO, at).expect("the count started over");
            reg.resolve_human(card, Choice::Deny, at).unwrap();
            assert!(!reg.refused.cooling(&identity(DEMO), at));
        }
    }

    /// A card that timed out or left with its connection was refused too; a
    /// petition nobody ever saw was not.
    #[test]
    fn a_card_that_ends_unanswered_counts_as_refused() {
        let start = t0();
        let timeout = PetitionConfig::default().consent_timeout;

        let mut reg = refused_once(start);
        card_up(&mut reg, DEMO, start).unwrap();
        assert_eq!(reg.expire_due(start + timeout).len(), 1);
        assert_eq!(card_up(&mut reg, DEMO, start + timeout), None);

        let mut reg = refused_once(start);
        let conn = reg.register_connection();
        let Admission::Pending { petition } =
            reg.admit(request(DEMO, conn, 10), start, &realms(), false)
        else {
            panic!("must pend");
        };
        reg.mark_prompt_shown(petition);
        reg.withdraw_connection(conn, start);
        assert_eq!(card_up(&mut reg, DEMO, start), None);

        let mut reg = refused_once(start);
        let conn = reg.register_connection();
        for wire in [10, 20] {
            reg.admit(request(DEMO, conn, wire), start, &realms(), false);
        }
        reg.expire_due(start + timeout);
        assert!(card_up(&mut reg, DEMO, start + timeout).is_some());
    }

    /// What was queued when the human said no waits with its identity, and
    /// does not hold up anybody behind it.
    #[test]
    fn a_cooling_identitys_queued_petitions_are_passed_over() {
        let start = t0();
        let mut reg = refused_once(start);
        let first = card_up(&mut reg, DEMO, start).unwrap();
        let mut queue = |who| {
            let conn = reg.register_connection();
            match reg.admit(request(who, conn, 10), start, &realms(), false) {
                Admission::Pending { petition } => petition,
                other => panic!("must pend: {other:?}"),
            }
        };
        let (second, others) = (queue(DEMO), queue(OTHER));
        reg.resolve_human(first, Choice::Deny, start).unwrap();
        assert_eq!(reg.next_to_show(start), Some(others));
        reg.resolve_human(others, Choice::Allow(PersistenceRung::Once), start)
            .unwrap();
        assert_eq!(reg.next_to_show(start), None);
        assert_eq!(reg.next_to_show(start + COOL_DOWN_FIRST), Some(second));
    }

    /// After the dead-man switch every petition is `denied`, whatever the policy.
    #[test]
    fn a_sealed_registry_denies_at_admission() {
        for policy in [ConsentPolicy::Interactive, ConsentPolicy::AutoApprove] {
            let mut reg = registry(policy);
            reg.seal_dead_man();
            let conn = reg.register_connection();
            let res = expect_declined(
                reg.admit(request(DEMO, conn, 10), t0(), &realms(), false),
                Outcome::Denied,
            );
            assert!(!res.emit_closed, "no card ever began");
            assert_eq!(reg.pending_total(), 0);
        }
    }

    #[test]
    fn withdrawal_drops_only_the_closing_connections_petitions() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::Interactive);
        let a = reg.register_connection();
        let b = reg.register_connection();
        assert_ne!(a, b, "connection ids are never reused");

        for wire in [10, 20] {
            assert!(matches!(
                reg.admit(request(DEMO, a, wire), t0, &realms(), false),
                Admission::Pending { .. }
            ));
        }
        assert!(matches!(
            reg.admit(request(DEMO, b, 10), t0, &realms(), false),
            Admission::Pending { .. }
        ));

        assert_eq!(reg.withdraw_connection(a, t0), 2);
        assert_eq!(reg.pending_total(), 1);
        // Withdrawn petitions never time out (no ghost resolutions for a
        // dead connection); the survivor still does.
        let due = reg.expire_due(t0 + Duration::from_secs(3600));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].connection, b);
        // Idempotent.
        assert_eq!(reg.withdraw_connection(a, t0), 0);
    }

    #[test]
    fn the_default_rate_ceiling_backs_a_zero_request() {
        let t0 = t0();
        let mut reg = registry(ConsentPolicy::AutoApprove);
        let conn = reg.register_connection();

        // rate 0 -> the documented 20/s default, on the approval and on
        // the row its delivery-time insert mints.
        let Admission::Resolved(res) = reg.admit(request(DEMO, conn, 10), t0, &realms(), false)
        else {
            panic!("auto-approve resolves immediately");
        };
        let Verdict::Granted { grant } = res.verdict else {
            panic!("auto-approve grants");
        };
        assert_eq!(grant.effective.max_event_rate.get(), 20);
        assert_eq!(grant.issuer, Issuer::AutoApprovePolicy);
        let mut grants = GrantTable::new();
        let row = grant.insert_row(&mut grants, t0).unwrap();
        let (grant_row, _) = grants.get(row, t0).unwrap();
        assert_eq!(grant_row.constraints.max_event_rate.get(), 20);

        // An explicit rate is honored verbatim.
        let mut req = request(DEMO, conn, 20);
        req.max_event_rate = 5;
        let Admission::Resolved(res) = reg.admit(req, t0, &realms(), false) else {
            panic!("auto-approve resolves immediately");
        };
        let Verdict::Granted { grant } = res.verdict else {
            panic!("auto-approve grants");
        };
        assert_eq!(grant.effective.max_event_rate.get(), 5);
    }
}
