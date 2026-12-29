// SPDX-License-Identifier: MPL-2.0
//! The consent surface's input grab and decision routing (P1.7.2, issue
//! #38): the *trust* half of the consent surface.
//!
//! P1.7.1 drew a prompt. A prompt nobody can answer is not a consent
//! surface; a prompt an agent can answer — or can act around while the human
//! reads it — is worse than none, because it manufactures a record of
//! consent that was never given. This module closes both halves: while a
//! prompt is up, physical input belongs to the prompt and to nothing else,
//! and a click on one of its buttons becomes a petition resolution through
//! the same state machine every other consent path uses.
//!
//! # What "exclusively" has to mean
//!
//! `docs/protocol/05-vitrin_consent.md` on `shown`: "the prompt is visible.
//! All physical input now routes exclusively to it (the input grab)."
//! Read literally, which covers far more than clicks:
//!
//! - **Motion is consumed.** Not because a moving cursor authorizes
//!   anything, but because an app that tracks hover would otherwise learn
//!   the pointer path the human traced across a security decision — which
//!   button they hovered, in what order, for how long. That is a side
//!   channel out of the consent surface into the confined app, and it is
//!   free to close.
//! - **Scroll and key presses are consumed**, for the same reason plus a
//!   blunter one: a human answering a prompt is not typing at the app, so
//!   any key the app received during a prompt would be a keystroke aimed
//!   somewhere else.
//! - **Button presses are consumed**, and a press inside a button rectangle
//!   arms the decision its release commits (below).
//!
//! *Releases* — button and key alike — are the one deliberate exception,
//! and they are not a hole; see the pairing contract next.
//!
//! # Hold-until-release: why releases are always delivered
//!
//! [`crate::input::PreemptionHook`]'s pairing contract states it: a gate
//! that begins consuming while router-delivered presses are outstanding
//! should keep answering [`Gate::Deliver`] for releases. A prompt can appear
//! in the middle of a human's drag, and the press that began that drag is
//! already in the app. Consuming its release would leave the app holding a
//! button forever — a stuck mouse in a confined app is exactly the kind of
//! damage a security prompt must not cause.
//!
//! **The keyboard is the same argument and was initially the same bug.** A
//! prompt can equally appear while a human holds `Shift` or `Ctrl`. This
//! module once consumed key releases as well as key presses, on the reading
//! that "no key answers the prompt" made the whole keyboard inert — but
//! inert at the gate is not inert in the app, and the app was left holding
//! whatever was down when the prompt appeared. A latched modifier is worse
//! than a stuck mouse button: it silently rewrites the meaning of every
//! keystroke the human types after the prompt closes, and a latched letter
//! key autorepeats. So the rule here is uniform and has no exceptions worth
//! remembering: **this gate never consumes a release.**
//!
//! Blanket-delivering releases is safe rather than merely convenient,
//! because the router pairs releases **per button code and per keysym** and
//! drops any whose press it did not deliver ([`crate::input`]). So a
//! release reaches the app if and only if its own press did, which — since
//! presses during the grab are consumed — means only presses from before
//! the grab. Nothing the human aimed at the prompt can leak through, and no
//! bookkeeping in this module decides that: the router's pairing does. (The
//! per-keysym half of that pairing did not exist when this module was
//! written; it was added with this fix, because a rule enforced by the
//! router's own accounting is worth more than a shadow table here that
//! could drift from it across a shim generation.)
//!
//! It also composes with the physical device's own state machine. A button
//! cannot be pressed twice without an intervening release, so the release
//! that ends a pre-grab drag can never be mistaken for the release that
//! commits a prompt decision: the former has no armed button (its press was
//! not consumed by this gate), the latter always does.
//!
//! # The guard interval: a click already in flight decides nothing
//!
//! A prompt appears at a moment the human did not choose. The agent chose
//! it: the prompt goes up because `vitrin_realm.petition` arrived, the card
//! is centred deterministically, and so *where* the affirmative button will
//! land is computable in advance by whoever picked the timing. A human
//! reaching for something in the app, with the pointer already resting
//! where Allow is about to be drawn, would otherwise press-and-release into
//! a grant they never read — the click-through / tapjacking class that
//! Firefox (`security.notification_enable_delay`, 500 ms before a
//! permission prompt accepts activation), Android
//! (`FILTER_TOUCHES_WHEN_OBSCURED`) and Windows UAC's secure desktop all
//! defend against.
//!
//! So a press arriving within [`GUARD_INTERVAL`] of the prompt appearing
//! **arms nothing** — it is still consumed, so it never reaches the app
//! either; it simply cannot become a decision. The human's second click,
//! after they have had time to see what they are answering, works
//! normally. This is the same guard the keyboard section below proposes for
//! a future focus-ring design, applied now to the one surface that can
//! actually grant.
//!
//! **A picker's keyboard needs more than a clock from the raise**
//! (GHSA-q2hq-g3ff-m3ff). A click is one act; typing goes on, and an agent
//! that asks for a file in the middle of a sentence would have the rest of it
//! read as a filter and its Return as a confirm. So a picker listens only
//! after [`GUARD_INTERVAL`] without a key press, counted from the raise and
//! again from every key that comes before that. And no row is selected until
//! the human moves to one ([`crate::picker::session`]), so a slow typist's
//! letters and Return still hand over nothing. What is left is a human who
//! pauses, then sends an arrow and a Return meant for the app.
//!
//! The rejected cheaper alternative is worth recording: clearing the
//! remembered pointer position at raise, so the first hit test misses until
//! a fresh motion event proves the human moved after the card appeared.
//! That is not equivalent. It admits a press that follows motion by
//! microseconds (a human mid-sweep when the prompt appears is still a human
//! who has not read it), and it punishes the honest case where the button
//! genuinely is under the cursor. A clock is the honest measure of "has a
//! human had time to look at this", so the clock is what is used.
//!
//! # The grab cannot outlive its petition
//!
//! [`ConsentGrab::raise`] refuses a petition that is not pending — but a
//! petition can die *while its prompt is up*: the consent timeout fires, or
//! the petitioner disconnects. Nothing about those paths runs inside this
//! module, and a grab that kept consuming would hold the human's physical
//! input hostage forever, with no card that answers and no way for the
//! embedder to be told. That is a permanent input lockout produced by a
//! missed call, which is not a contract this module is entitled to write.
//!
//! Two independent backstops, deliberately not one:
//!
//! - [`ConsentGrab::judge`] carries the petition's own consent deadline and
//!   **stops consuming the instant it passes**. This one does not depend on
//!   the embedder at all: the worst case is a card left painted with no
//!   grab behind it (inert pixels), never a human who cannot use their
//!   machine.
//! - [`ConsentGrab::retire_stale`] lowers a prompt whose petition has left
//!   the pending table, and [`ConsentGrab::raise`] performs the same
//!   self-heal before refusing a new petition — so an embedder that drives
//!   the queue at all recovers the pixels too, and a dead prompt can never
//!   block the next one.
//!
//! **Neither backstop is disarmed by a seat pause** (a VT switch on the
//! bare-metal backend), and that is what makes D-030(4)'s answer cost almost
//! no new mechanism. The calloop loop keeps dispatching while the seat holds
//! the devices — the principal sockets and the sweep timer are unaffected — so
//! `crate::session`'s sweep still runs, `PetitionRegistry::expire_due` still
//! resolves `timed_out`, and `service_consent_round`'s `retire_stale` still
//! takes the pixels down. A petition raised or pending across a VT switch
//! therefore **already** fails closed with no new timer, which is why "hold it
//! pending and let the existing sweep resolve it" is a description of the
//! machinery rather than an aspiration. The one thing that had to change is
//! that no *new* prompt is raised while the screen is not ours
//! ([`crate::session::PromptVisibility`]), because raising one would journal
//! `Shown` for a card that reached no panel.
//!
//! # Press arms, release commits
//!
//! A decision is taken on the *release*, and only if the pointer is still
//! inside the same button its press armed. That is not decoration:
//!
//! - It is the affordance every desktop toolkit has trained into every
//!   human — press, notice the mistake, slide off, release, nothing
//!   happens. A consent prompt is precisely the dialog where "I clicked the
//!   wrong thing" must stay recoverable, because one of the buttons hands
//!   an agent authority over the human's screen.
//! - Press-to-decide would make a stray click during the ~0 ms between the
//!   prompt appearing and the human noticing it into an irrevocable grant.
//!   The window is small; the loss is total.
//!
//! A press that lands outside every button arms nothing, and its release
//! decides nothing: clicking the card's body or the scrim is inert, which is
//! also the conventional behaviour of a modal dialog.
//!
//! # Why agent input is *not* consumed here
//!
//! This gate consumes `physical` input only. Emulated events pass through
//! untouched, which looks wrong for about ten seconds and is in fact the
//! only defensible answer:
//!
//! - **For the principal being asked about, nothing arrives anyway.** The
//!   enforcement chokepoint refuses its actuations `consent_held` while its
//!   own prompt is up ([`crate::enforcement`], step 5b), *before* the
//!   actuation is ever wrapped as an input event. The gate would consume a
//!   stream that is already empty.
//! - **For any other principal, consuming would silently overturn an
//!   authority decision.** The IDL is explicit on `consent_held`: "the
//!   principal's own pending petition has a prompt up; that principal's
//!   actuation is refused ... **other principals' grants are unaffected**."
//!   An event that reaches this gate with an emulated tag has already been
//!   admitted by the chokepoint against a live grant. Dropping it here would
//!   deny an authority the core just granted, invisibly — no refusal, no
//!   terminal, a spent rate-limit token and possibly a consumed `once` use
//!   for nothing. Silent denial is the failure mode this codebase refuses
//!   everywhere else.
//! - **The router must not grow an authority check.** [`crate::input`]'s
//!   module docs make that a rule: "by the time an event reaches it, the
//!   authority question is settled". A gate that judged emulated events by
//!   which principal was mid-prompt would be a second enforcement path in
//!   the one module documented to have none.
//!
//! What the origin check does *not* excuse is being untested. "An agent
//! cannot answer its own prompt" is the single most load-bearing sentence
//! in this module and it rests on one `if` above the match in
//! [`ConsentGrab::judge`]; a refactor that let emulated events fall through
//! to the match while still returning [`Gate::Deliver`] would keep every
//! routing property true and hand an agent the ability to click Allow with
//! the human's own cursor position. So it is pinned directly, by aiming an
//! emulated click at a real button rectangle — see
//! `an_agent_cannot_answer_the_prompt_it_petitioned_for`.
//!
//! **Known divergence, flagged for the protocol track (not fixable here).**
//! `docs/protocol/05-vitrin_consent.md` line 84 says agent actuation is
//! refused "under any grant" while a prompt is shown, which is *wider* than
//! the IDL's `consent_held` summary quoted above
//! (`protocol/vitrin-v0.xml`: "other principals' grants are unaffected").
//! Where prose and IDL disagree the IDL wins (repo CLAUDE.md), so the
//! per-principal reading is what is implemented, and the prose page needs a
//! `track:protocol` amendment to match — the same treatment the
//! whole-pixel-motion sentence got in [`crate::input`]. This is stated here
//! rather than left in a review comment because a reader who consults page
//! 05 will otherwise believe the wider guarantee holds. Reachable only with
//! two principals holding live grants; multi-agent arbitration ("physical
//! preempts agent", PRD Doc 2 §8) is Phase 2 regardless, and v0 has one
//! agent.
//!
//! # The keyboard question (decided: the prompt is pointer-only)
//!
//! Keys are consumed while a prompt is up, and **no key answers it**. Three
//! reasons, in order of weight:
//!
//! 1. **Type-through.** A prompt can appear while a human is typing at the
//!    app. If Enter (or Space, or any key) committed the affirmative choice,
//!    an already-in-flight keystroke aimed at a text field would grant an
//!    agent authority over the screen. Every keystroke arriving in the first
//!    moments of a prompt is, by construction, a keystroke aimed at
//!    something else. Real elevation prompts fight the same problem — Windows
//!    UAC moves to a secure desktop, GNOME's polkit dialog refuses to
//!    default-focus the affirmative action — and the MVP's answer is simply
//!    not to offer the surface. (The pointer faces the identical problem
//!    and cannot decline to offer the surface, which is what
//!    [`GUARD_INTERVAL`] is for.)
//! 2. **Escape is spoken for.** P1.7.3 makes hold-Esc the revocation chord.
//!    Binding Esc to Deny here would give one key two different
//!    security meanings depending on state the human cannot see, and would
//!    force P1.7.3 to carve out an exception. **Esc has no meaning in the
//!    consent grab** — deliberately, so P1.7.3 inherits it unencumbered.
//!    (It is still *consumed*, like every other key, so the app never sees
//!    it; the revocation watcher rides the non-consuming `observe` tap and
//!    is unaffected — that is exactly why that tap exists.)
//! 3. **Refusal is already reachable without a key.** A human who will not
//!    or cannot use the pointer simply does not answer, and the petition
//!    resolves `timed_out` at [`crate::petitions::PetitionConfig::consent_timeout`].
//!    The keyboard's absence therefore fails closed, never open. **The same
//!    is true of a human who is not there to answer at all** — behind a lock,
//!    or on another VT while the seat holds this session's devices. Absence
//!    fails closed by the same route, through the same sweep, which is why
//!    holding a petition pending across a pause needs no new refusal code and
//!    no wire change (D-030(4)).
//!
//! The cost is real and is not hidden: a keyboard-only human cannot approve
//! a petition. The honest fix is a focus ring with an activation key that is
//! neither Esc nor Enter, reusing [`GUARD_INTERVAL`] so type-through stays
//! impossible. That is a design task with an accessibility surface of its
//! own, deferred rather than half-built.
//!
//! # Geometry: one origin function, one view size
//!
//! Hit-testing uses [`super::render::Card::buttons`] — card-local rectangles
//! produced by the same pass that painted them — translated by the same
//! [`crate::paint::centered`] the compositor positions the card with. Renderer and
//! grab cannot disagree about where a button is, because neither computes a
//! layout the other does not.
//!
//! That leaves exactly one way for a hit test to go wrong: a stale view
//! size, which would shift the whole button row and could turn a click aimed
//! at Deny into an Allow. So the view is not cached at arm time; the embedder
//! feeds it with [`ConsentGrab::set_view`] **from the same value it passes to
//! [`crate::input::InputRouter::route_physical`], in the same step** — see the nested
//! backend's `handle_input`, where the two sit on adjacent lines and read one
//! local. A view that could drift is a view that came from somewhere else.
//!
//! # Interaction with the replica problem (issue #85)
//!
//! A confined app can still draw a byte-identical copy of the consent card,
//! but issue #85 has since landed the trusted indicator that lets a human tell
//! the two apart — a per-session secret colour, minted at startup and painted
//! as a reserved band plus the genuine card's frame on a display path the app
//! cannot observe, which on bare metal means **the VT this core holds DRM
//! master on and no other** (that scope is [`crate::consent::indicator`]'s to
//! state; this page restates it and does not own it). This module contributes
//! a *second*, independent line of defence, worth stating because it holds
//! even if a human misses the frame: **a replica gets no input grab.** Clicking
//! a real prompt's buttons produces no app-visible input at all, while clicking
//! a replica behaves like clicking an app — the app sees the press, the
//! release, and every motion between. So the app cannot both forge the pixels
//! *and* silently harvest the human's clicks the way a real prompt's grab
//! prevents; the indicator is what lets the human refuse before clicking at
//! all.
//!
//! **One conditional worth naming, because bare metal introduces it.** The
//! grab's guarantee assumes the seat has actually given the input devices
//! back. `crate::backend::drm`'s activate arm handles a failed
//! `libinput_resume` non-fatally — "this session has the panel but no physical
//! input" — and in that state a real prompt is on screen and receives nothing.
//! The second line of defence is then **vacuous rather than violated**: no
//! input reaches the grab, and none reaches the app either. The core logs it
//! loudly, and the petition fails closed to `timed_out` exactly as D-030(4)
//! prescribes.
//!
//! # Wired at runtime (issue #90)
//!
//! This gate is now driven end to end, by **both** backends that have a human
//! in front of them. The nested backend carries it in its router (so the grab
//! is live the instant a prompt is raised) and feeds it the view size on every
//! input event; the bare-metal backend does the same through the same
//! `NestedHook` and the same `set_view` call, off libinput. Once per dispatch
//! round [`crate::session::service_consent_round`] calls [`ConsentGrab::raise`]
//! for the front pending petition, drains the decisions this gate produced into
//! [`PetitionRegistry::resolve_human`], and lowers a card whose petition has
//! left the table. So under `--consent=interactive` a running `vitrind` really
//! does show the prompt and grab physical input while it is up.
//!
//! **The two configuration refusals are a pair, and they point in opposite
//! directions.** `--headless` has no display and no physical input device, so
//! it is refused *with* `--consent=interactive` at startup — there would be
//! nothing to draw the card on and nothing to answer it with. `--drm` is
//! refused *without* it (D-029(3)): that backend **is** the display and the
//! keyboard, so every petition can be shown and answered, and auto-approving on
//! the machine that is somebody's actual desktop is the fail-open posture
//! refused everywhere else configuration is read.
//!
//! Bare metal adds one thing neither other backend has: a screen that can be
//! taken away mid-run. `raise` is therefore gated on
//! [`crate::session::PromptVisibility`], so a petition arriving while the seat
//! holds this session's devices is never journalled as shown (D-030(4)).
//!
//! The mechanism below is additionally exercised in isolation by this module's
//! tests, through the real router and the real wire to a mock shim.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use vitrin_protocol::generated::vitrin_actuator_pointer::{Axis, ButtonState};
use vitrin_protocol::generated::vitrin_consent::ConsentState;
use vitrin_protocol::generated::vitrin_shim_seat::{KeyState, Origin};

use crate::designation::DesignationId;
use crate::input::{Gate, PreemptionHook, SeatInput, SeatInputKind};
use crate::petitions::{PetitionId, PetitionRegistry, PromptRoute};
use crate::picker::keys::{decode as decode_picker_key, PickerStep};
use crate::recorder::{Event, Recorder};

use super::render::{ChoiceBox, SlotBox};
use super::PanelContent;
use crate::paint::centered;

use super::{Choice, ConsentSurface};

/// How long after a prompt appears its buttons refuse to arm (module docs:
/// the guard interval).
///
/// 500 ms is chosen to match the best-known precedent rather than invented:
/// Firefox holds its permission prompts inert for
/// `security.notification_enable_delay` = 500 ms for exactly this attack.
/// The lower bound is human: reaction time to an unexpected visual change
/// is ~250 ms *before* any reading happens, so anything shorter would
/// certify a click the human could not have evaluated. The upper bound is
/// that this delay is paid by every honest human on every prompt, and a
/// prompt that ignores a deliberate click feels broken; a full second reads
/// as a bug, half a second reads as the dialog appearing.
///
/// It is not a security boundary on its own — a human who waits and then
/// misreads the card is not helped by any timer — but it removes the entire
/// class of grants that come from a click aimed at something else.
pub(crate) const GUARD_INTERVAL: Duration = Duration::from_millis(500);

/// **What the raised prompt is about.**
///
/// One grab, two subjects, and they are deliberately one type rather than
/// two parallel `Option` fields. The property that matters is that *at most
/// one* of them can be up: a designation's picker and a petition's card both
/// seize the human's whole physical input, and two of those at once is a
/// human being asked two security questions with one keyboard. An enum makes
/// that exclusion structural; two fields would make it a rule somebody has to
/// keep applying.
///
/// It is also what turned every "is a prompt up?" call site into a decision.
/// [`ConsentGrab::raised_petition`] answers "is a *petition's* card up", which
/// is what a petition queue wants, and
/// [`ConsentGrab::raised`] answers "is the human's input seized", which is
/// what a raise guard wants. The single `armed_petition()` this replaced
/// answered the first question at a site that needed the second, so
/// `service_consent_round` would have raised a petition card straight over a
/// live picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Subject {
    Petition(PetitionId),
    Designation(DesignationId),
    /// The grants panel (P2.6.10, issue #194). It carries no id because there
    /// is one panel and nothing is waiting on it: nobody asked for it but the
    /// human.
    Grants,
}

/// One decision the human took on a prompt, waiting for the embedder to
/// route it into the petition state machine
/// ([`PetitionRegistry::resolve_human`]).
///
/// Carries the petition id rather than just the choice so a decision can
/// never be applied to whatever petition happens to be pending when it is
/// drained: the registry refuses an id that is no longer pending, so a
/// decision that raced a timeout or a withdrawal fails closed instead of
/// landing on the next petition in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Decision {
    pub petition: PetitionId,
    pub choice: Choice,
}

/// The prompt currently grabbing input: which petition it asks about, and
/// the geometry a hit test needs.
///
/// The button rectangles are **card-local**, exactly as
/// [`super::render::rasterize`] produced them; the card's origin in the view
/// is derived at hit-test time from the current view size (module docs), so
/// nothing here can hold a stale position.
#[derive(Debug)]
struct ArmedPrompt {
    subject: Subject,
    /// The rasterized card's size, for the centering computation.
    card: (u32, u32),
    /// When this prompt went up. A press before `raised_at + `
    /// [`GUARD_INTERVAL`] arms nothing (module docs: the guard interval).
    raised_at: Instant,
    /// Since when no key has been pressed, while a picker is still waiting
    /// for the keyboard to go quiet; `None` once it listens (module docs:
    /// the guard interval). Read for the two keyboard-driven cards only.
    waiting_for_quiet: Option<Instant>,
    /// The subject's own deadline, copied at raise: a petition's consent
    /// deadline from the registry, a designation's from its ledger ticket.
    /// Past it the grab stops consuming even if nobody lowered the prompt —
    /// the backstop against a permanent human input lockout (module docs).
    ///
    /// **One clock for both subjects, deliberately.** A picker could have had
    /// its own timer; it does not, because the backstop below is written once
    /// and a second clock would be a second thing that can disagree with the
    /// ledger about when an obligation died.
    deadline: Instant,
    /// Whether this prompt can still be answered, and the state that only an
    /// unanswered one has.
    answerable: Answerable,
}

/// Whether a raised prompt can still be answered.
///
/// **This replaced a `decided: bool`, and the replacement is the point.** A
/// flag says "do not act on this"; something has to keep checking it, and
/// every way that check can be forgotten is a way a card gets answered twice.
/// Here the geometry an answer needs — the choice rectangles, and the panel a
/// navigable card has — lives *inside* [`Answerable::Open`] and is **dropped**
/// when the prompt is answered. So a second decision is not refused, it is
/// unreachable: [`ConsentGrab::hit_test`] has no rectangles to hit and
/// [`ConsentGrab::commit`] has nothing to commit, because those fields no
/// longer exist on this value.
///
/// The grab still consumes input in either state, and that is unchanged and
/// load-bearing: the card is on screen until the embedder lowers it, and
/// input must not start reaching the app in the gap.
///
/// The transition is one infallible assignment (`answerable = Answered`), not
/// a take-and-put-back. That matters because `ConsentGrab` is shared through
/// `Rc<RefCell<..>>` (`backend/drm.rs`), where a fallible move out of `self`
/// with an early return between the take and the restore would leave a card
/// on screen with no state behind it — a worse failure than the flag this
/// replaces.
#[derive(Debug)]
enum Answerable {
    /// Still answerable: the human can arm a choice, commit it, and — when
    /// the card drew a panel — navigate.
    Open(Open),
    /// Answered. Carries nothing on purpose: no rectangles, no panel, no
    /// second decision.
    Answered,
}

/// The state a prompt has only while it is still answerable.
#[derive(Debug)]
struct Open {
    /// Every choice and where it was drawn, card-local, in render order.
    buttons: Vec<ChoiceBox>,
    /// The interactive panel — `Some` **exactly when the raised card drew
    /// one**, which is the only thing that makes a prompt navigable. There
    /// is no interactive flag beside this; see
    /// [`super::render::Card::panel`].
    panel: Option<Panel>,
}

/// The live state of a navigable card's panel.
///
/// Hover and scroll live here and nowhere else. Neither confers authority:
/// the only thing that leaves this grab is a [`Navigation`] the embedder
/// folds into new content, and the only thing that grants anything is still
/// a [`Decision`].
#[derive(Debug)]
struct Panel {
    /// Every slot and where it was drawn, card-local. Re-snapshotted whole by
    /// every refresh, on `buttons`' reasoning: geometry that was not produced
    /// by the pass that painted it can disagree with the pixels.
    slots: Vec<SlotBox>,
    /// The slot the pointer is resting on, if any.
    hover: Option<u16>,
    /// A press held inside a slot: the button code, which slot, and the
    /// content epoch it was armed in.
    pressed: Option<(u32, u16, u64)>,
    /// Bumped by every content refresh that changed anything.
    ///
    /// **This is the panel's version of the guard interval.** Activating a
    /// slot can change what the slots mean — stepping into a directory
    /// relabels every row while the human's finger is still resting on one —
    /// so a press armed against the old content must not commit against the
    /// new. A press whose epoch no longer matches is stale and activates
    /// nothing. It is deliberately *not* [`GUARD_INTERVAL`]: the guard is a
    /// clock against a card appearing under a descending finger, and this is
    /// an identity check against content changing under a resting one.
    epoch: u64,
    /// Sub-detent scroll accumulator in `value120` units, so a
    /// high-resolution wheel emits one step per detent rather than one per
    /// fractional event.
    accum: i32,
}

impl Panel {
    /// A freshly drawn panel: the slots the renderer just painted, nothing
    /// hovered, nothing pressed, epoch zero.
    fn new(slots: Vec<SlotBox>) -> Self {
        Self {
            slots,
            hover: None,
            pressed: None,
            epoch: 0,
            accum: 0,
        }
    }
}

/// One **non-terminal** thing the human did to a navigable card.
///
/// [`Decision`]'s sibling, and deliberately a separate type rather than a new
/// [`Choice`] variant: `Choice` is exhaustively matched in four places so a
/// persistence rung cannot reach a screen unnamed, and its labels are
/// `&'static str` so a caption that was not compiled in cannot exist. A
/// navigation is not a decision, grants nothing, and must not weaken either
/// property by sharing their type.
///
/// Carries its [`Subject`] for [`Decision`]'s own reason: the embedder may
/// drain this queue after the prompt was lowered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Navigation {
    pub subject: Subject,
    pub step: Step,
}

/// What the human did to a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The pointer came to rest on a slot, or left the panel (`None`).
    /// Presentation only — a hover confers nothing.
    Hover(Option<u16>),
    /// A press and its matching release both landed on the same slot, with
    /// the panel's content unchanged in between.
    Activate(u16),
    /// Scrolled by whole detents; negative is toward the top of the list.
    Scroll(i16),
}

/// What a panel refresh did to the card.
///
/// Returned rather than inferred so the caller cannot forget to ask: the
/// guard-restart question ("did anything move under the human's finger?") is
/// answered by the type rather than by remembering to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Applied {
    /// The content was equal to what is already on screen. Nothing was
    /// re-rasterized and no texture was invalidated.
    Unchanged,
    /// The panel was repainted at the same geometry. The card's size, its
    /// origin and its choice row are all where they were, so nothing moved
    /// under the pointer and the guard is **not** restarted.
    Redrawn,
    /// The card's size changed. **Unreachable while the panel's height is a
    /// constant** ([`super::render::PANEL_ROWS`]), and reported rather than
    /// asserted because an assertion vanishes in the release build CI also
    /// runs. A caller seeing this has a resized card whose Deny button may
    /// have moved, and the refresh is refused rather than applied.
    Reshaped,
}

/// The consent input grab: the state [`ConsentGate`] judges against, shared
/// between the router (which owns the gate) and the embedder (which raises
/// and lowers prompts and drains decisions).
///
/// Shared by `Rc<RefCell<..>>`, the shape every piece of hook-side state the
/// embedder also touches uses (the dead-man switch, the router's presence
/// record).
#[derive(Debug)]
pub(crate) struct ConsentGrab {
    prompt: Option<ArmedPrompt>,
    /// The composed realm view's size — the space pointer events arrive in.
    /// Fed by the embedder from the same value it routes with (module docs).
    view: (u32, u32),
    /// Last known **physical** pointer position, in view coordinates.
    ///
    /// Deliberately not updated by emulated motion, even though v0 shares
    /// one cursor between origins: if an agent's pointer moves could
    /// relocate the position this grab hit-tests, an agent holding a
    /// pointer grant could slide the hit target under the human's finger
    /// and turn a click aimed at Deny into an Allow. The human's hit test
    /// follows the human's device and nothing else.
    pointer: Option<(f64, f64)>,
    /// The button code currently held down inside a choice, and which
    /// choice — the press that a matching release commits.
    armed: Option<(u32, Choice)>,
    /// Decisions taken and not yet drained (FIFO). Bounded in practice by
    /// one per raised prompt: answering drops the geometry a second decision
    /// would need ([`Answerable`]).
    decisions: VecDeque<Decision>,
    /// Picker steps a key produced on a raised **designation**, not yet
    /// drained (FIFO).
    ///
    /// A separate queue from `navigations` rather than a third `Step`
    /// variant, for [`Navigation`]'s own reason one level down: a picker step
    /// is decoded from a *key*, is meaningful only while a designation is up,
    /// and is drained by a different round
    /// ([`crate::session::service_picker_round`]) than the one that folds a
    /// pointer navigation into panel content. Sharing a queue would let one
    /// round silently swallow the other's work.
    ///
    /// Each entry carries the designation it was typed against, exactly as a
    /// [`Decision`] carries its petition and for the identical reason: the
    /// embedder may drain after the picker was lowered, and a step must never
    /// land on whatever designation happens to be up when it is drained.
    steps: VecDeque<(DesignationId, PickerStep)>,
    /// Steps a key produced on the raised **grants panel**, not yet drained
    /// (FIFO). Its own queue for `steps`' reason: another round drains it.
    grants_steps: VecDeque<PickerStep>,
    /// Navigations taken and not yet drained (FIFO).
    ///
    /// Bounded by [`MAX_NAVIGATIONS`] rather than by one-per-prompt, because
    /// unlike a decision a navigation is not terminal: a human can hover and
    /// scroll as long as the card is up. An embedder that stops draining must
    /// not be able to grow this without limit, so the oldest are dropped —
    /// stated here because dropping the oldest hover is harmless (the newest
    /// is the truth) while dropping the oldest *activation* would not be, and
    /// that is exactly why an activation is not something this queue may
    /// silently lose. See [`Self::push_navigation`].
    navigations: VecDeque<Navigation>,
    /// How long the event being routed may already have waited for this
    /// process ([`Self::set_input_age`]).
    input_age: Duration,
}

/// How many undrained navigations the grab will hold.
///
/// One dispatch round's worth of pointer motion across a panel, with room to
/// spare: the embedder drains every round, so reaching this bound means an
/// embedder that stopped draining while a card is still up.
const MAX_NAVIGATIONS: usize = 64;

/// How many undrained picker steps the grab will hold.
///
/// [`MAX_NAVIGATIONS`]' sibling, and deliberately smaller: these come from
/// the keyboard, so one round's worth is bounded by autorepeat rather than by
/// pointer motion, and every one of them is a deliberate act the embedder
/// should be consuming the same round it was typed.
const MAX_PICKER_STEPS: usize = 32;

/// One scroll detent, in the kernel's `value120` units.
const SCROLL_DETENT: i32 = 120;

impl ConsentGrab {
    /// An idle grab: no prompt, nothing consumed, a zero view until the
    /// embedder feeds one.
    ///
    /// The zero view is fail-closed rather than merely unset: with it, the
    /// card's derived origin is far off-screen and every hit test misses, so
    /// an embedder that raised a prompt without ever calling
    /// [`Self::set_view`] would produce an unanswerable prompt that resolves
    /// `timed_out` — refusal — never a prompt whose buttons landed
    /// somewhere unintended.
    pub fn new() -> Self {
        Self {
            prompt: None,
            view: (0, 0),
            pointer: None,
            armed: None,
            decisions: VecDeque::new(),
            navigations: VecDeque::new(),
            steps: VecDeque::new(),
            grants_steps: VecDeque::new(),
            input_age: Duration::ZERO,
        }
    }

    /// Tell the grab how long ago the events of this turn may have happened,
    /// at most.
    ///
    /// While the core is busy, the human's keys and clicks queue. The guard
    /// asks what the human could have seen when they acted, so it judges an
    /// event by when it happened: judged by when it was read, one long stall
    /// would let everything typed during it through. An embedder that never
    /// waits need not call this.
    pub fn set_input_age(&mut self, age: Duration) {
        self.input_age = age;
    }

    /// When the event being routed happened, at the earliest.
    fn happened(&self, now: Instant) -> Instant {
        now.checked_sub(self.input_age).unwrap_or(now)
    }

    /// Tell the grab the size of the view pointer events arrive in.
    ///
    /// MUST be called with the same `view` the embedder passes to
    /// [`crate::input::InputRouter::route_physical`], in the same step — module docs
    /// explain why a view sourced anywhere else is a correctness hazard
    /// rather than a stale cache.
    pub fn set_view(&mut self, view: (u32, u32)) {
        self.view = view;
    }

    /// Raise `petition`'s prompt: put it on screen, mark it shown in the
    /// registry, seize physical input, and record that a human was asked —
    /// **one call**, so "visible", "input grabbed", "`consent_held` holds"
    /// and "the log says so" cannot drift apart. That was the seam
    /// [`ConsentSurface::show`] was documented to leave for this task, and
    /// this is the only place in the core that takes it.
    ///
    /// Returns where the petitioner's `vitrin_consent.state(shown)` must be
    /// sent — the caller's remaining job, because only the connection's
    /// `PrincipalServer` may speak on the wire
    /// ([`crate::principal::PrincipalServer::emit_consent_shown`]). That
    /// call is now *only* the wire: the flight-recorder entry is written
    /// here, at the moment core state actually changed, because
    /// `emit_consent_shown` can refuse for routing and liveness reasons
    /// (including the expected race where the petitioner dies as its prompt
    /// goes up) and a session where the human was asked must not be
    /// reconstructible as one where they were not.
    ///
    /// `None` — and nothing newly shown — in three cases:
    ///
    /// - **`petition` is not pending** (resolved, timed out, or withdrawn
    ///   between queueing and raising). A prompt for a petition that no
    ///   longer exists must not be renderable, and must certainly not grab a
    ///   human's input.
    /// - **A different petition's prompt is already up.** One prompt at a
    ///   time, enforced here rather than trusted to the caller: replacing an
    ///   armed prompt would leave the *previous* petition marked
    ///   `prompt_shown` in the registry with nothing on screen for it, so
    ///   `consent_held` would keep refusing that principal's actuations
    ///   for a prompt no human can see. A queue advances by
    ///   [`Self::lower`] then `raise`, which is also the only order in
    ///   which the human ever sees what they are answering.
    /// - **The renderer produced no card** — defence in depth; nothing is
    ///   left shown or grabbed.
    ///
    /// # Re-raising the same petition is a true no-op
    ///
    /// The natural embedder shape is "ensure the front-of-queue prompt is
    /// up", called every loop iteration, so this must cost nothing and
    /// change nothing. It once did neither: it re-ran `surface.show`
    /// (bumping the generation, which invalidates P1.7.1's card raster and
    /// the nested backend's window texture — a full re-upload at frame
    /// cadence) and rebuilt [`ArmedPrompt`] with `decided: false`, silently
    /// re-opening a prompt the human had already answered so a second click
    /// could queue a second decision. Now the same-petition path returns the
    /// route without touching the surface or any grab state.
    ///
    /// # Self-healing an armed prompt whose petition died
    ///
    /// If the armed petition has left the pending table (timeout,
    /// withdrawal, a resolution the embedder has not routed yet) this
    /// lowers it before doing anything else. Without that, `raise` returned
    /// `None` while leaving the dead petition's card composited and the
    /// human's input grabbed — indistinguishable, to the caller, from
    /// "someone else's prompt is up, retry later", which is exactly the
    /// reading that turns a missed `lower` into a permanent input lockout.
    pub fn raise(
        &mut self,
        petition: PetitionId,
        now: Instant,
        petitions: &mut PetitionRegistry,
        surface: &mut ConsentSurface,
        recorder: &mut Recorder,
    ) -> Option<PromptRoute> {
        // **A designation's picker is never replaced by a petition's card.**
        // The check is on [`Self::raised`] rather than on
        // [`Self::raised_petition`], and that is the whole point of the
        // subject enum: with the old petition-only accessor this test read
        // `None` while a picker held the human's input, and a petition card
        // would have been raised straight over it.
        if let Some(current @ (Subject::Designation(_) | Subject::Grants)) = self.raised() {
            tracing::warn!(
                ?current,
                incoming = %petition,
                "refusing to replace a raised card with a consent prompt; lower it first"
            );
            return None;
        }
        if let Some(current) = self.raised_petition() {
            if petitions.pending_route(current).is_none() {
                // The armed petition died under us: take its card down and
                // release the grab before considering the new one.
                tracing::debug!(
                    %current,
                    "lowering a raised prompt whose petition is no longer pending"
                );
                self.lower(petitions, surface);
            } else if current != petition {
                tracing::warn!(
                    %current,
                    incoming = %petition,
                    "refusing to replace a raised consent prompt; lower it first"
                );
                return None;
            } else {
                // Already up, still pending: nothing to do, and nothing may
                // be touched (doc comment above).
                return petitions.pending_route(petition);
            }
        }
        // Every lookup first: nothing is shown or grabbed until the
        // petition has proven it is still pending.
        let content = petitions.prompt_content(petition)?;
        let route = petitions.pending_route(petition)?;
        let deadline = petitions.pending_deadline(petition)?;

        // Presentation before registry state, deliberately: everything up
        // to here is undoable with a `dismiss`, while the registry's
        // `prompt_shown` flag is what the enforcement chokepoint reads for
        // `consent_held`. Setting it last means no failure path can leave a
        // petition marked "a human is looking at this" with nothing on
        // screen -- a state that would refuse that principal's actuations
        // for a prompt nobody can answer, until the timeout.
        surface.show(content);
        // `show` just set the prompt, so the card rasterizes. The `else`
        // arm is defense in depth against a renderer returning nothing.
        let Some(card) = surface.card() else {
            surface.dismiss();
            return None;
        };
        let armed = ArmedPrompt {
            subject: Subject::Petition(petition),
            card: (card.width, card.height),
            raised_at: now,
            waiting_for_quiet: Some(now),
            deadline,
            // Open, with whatever the renderer actually painted. `panel` is
            // `Some` exactly when `rasterize` drew one, so a card is
            // navigable because there is a panel on the screen -- never
            // because a flag beside the pixels said so.
            answerable: Answerable::Open(Open {
                // **`Card::buttons` is already narrowed to petition
                // decisions** (`ButtonBox::as_choice`, applied in
                // `draw_card`). A picker card paints Confirm and Cancel;
                // neither is a `Choice`, so neither can be hit-tested into a
                // `Decision` -- which names a `PetitionId` a designation does
                // not have.
                buttons: card.buttons.clone(),
                panel: card.panel.clone().map(Panel::new),
            }),
        };
        // Checked rather than `debug_assert`ed: assertions vanish in the
        // release build CI also runs, and a grab held with no `consent_held`
        // behind it is exactly the failure that must not happen quietly.
        // Unreachable -- the petition was pending three statements ago, in
        // this same borrow.
        if !petitions.mark_prompt_shown(petition) {
            tracing::error!(%petition, "petition vanished mid-raise; no prompt shown");
            surface.dismiss();
            return None;
        }
        self.prompt = Some(armed);
        // A press held from before the prompt cannot arm one of its
        // buttons: arming requires a press this gate consumed.
        self.armed = None;
        // Last, once the state it describes is all true: the human is now
        // being asked, and the log says so whatever happens on the wire.
        recorder.record(Event::ConsentTransition {
            connection: route.connection,
            consent_wire_id: route.consent_wire_id,
            state: ConsentState::Shown,
            petition: Some(petition),
        });
        Some(route)
    }

    /// Take the prompt down and release the grab — every path that ends a
    /// prompt: a decision drained, the consent timeout, the petitioner
    /// disconnecting, or a queue advancing to the next petition.
    /// Idempotent.
    ///
    /// Takes the registry because taking a card off screen is a registry
    /// fact, not only a presentation one. The original code did not, on the
    /// argument that "a petition's `prompt_shown` flag dies with its
    /// pending entry, so `consent_held` stops holding at the same moment
    /// the petition leaves the table" — true when `lower` follows a
    /// resolution, and false on the other path this module itself
    /// prescribes. A queue advances by `lower` then `raise`, and the
    /// lowered petition is *still pending*: it went back to `queued`,
    /// nothing on screen, no input grab. Leaving it marked `shown` made
    /// `prompt_up_for` keep answering `true`, so the enforcement
    /// chokepoint refused that principal's every actuation `consent_held`
    /// — citing a prompt no human could see — until the consent timeout.
    /// [`PetitionRegistry::mark_prompt_hidden`] is a no-op for a petition
    /// that already left the table, so the resolution path is unaffected.
    ///
    /// Queued decisions for the prompt being lowered are dropped, for the
    /// same reason the in-flight press is: both are answers to a card that
    /// is no longer on screen. Keeping them was an unexplained asymmetry
    /// with a real edge — on the queue-advance path the petition is still
    /// pending, so a decision drained long afterwards would resolve it with
    /// no prompt visible anywhere. Losing an undrained decision instead
    /// costs at worst a timeout, which is refusal: the fail-closed
    /// direction. Embedders should still drain before lowering; this is the
    /// backstop, not the contract.
    pub fn lower(&mut self, petitions: &mut PetitionRegistry, surface: &mut ConsentSurface) {
        surface.dismiss();
        if let Some(prompt) = self.prompt.take() {
            match prompt.subject {
                Subject::Petition(petition) => {
                    petitions.mark_prompt_hidden(petition);
                    self.decisions.retain(|d| d.petition != petition);
                }
                // A designation holds no `prompt_shown` flag in the petition
                // registry -- there is no petition -- and it can queue no
                // [`Decision`], because its raised prompt carries no choice
                // rectangles at all (see [`Self::raise_picker`]). What it can
                // have queued is picker steps, and those are dropped here for
                // the decisions' own reason: they are answers to a card that
                // is no longer on screen.
                Subject::Designation(id) => self.steps.retain(|(step_id, _)| *step_id != id),
                Subject::Grants => self.grants_steps.clear(),
            }
        }
        self.armed = None;
    }

    /// Lower the prompt if its petition has left the pending table, and
    /// report whether it did.
    ///
    /// The embedder's per-iteration hygiene call, next to
    /// [`PetitionRegistry::expire_due`]: it turns "remember to lower on
    /// every one of the three removal paths" into "ask once per turn". Note
    /// that [`Self::judge`] already refuses to hold the grab past the
    /// petition's deadline without any help — this is what takes the
    /// *pixels* down, and what frees the queue for the next petition.
    pub fn retire_stale(
        &mut self,
        petitions: &mut PetitionRegistry,
        surface: &mut ConsentSurface,
    ) -> bool {
        // Petitions only: a designation's liveness is the ledger's answer,
        // not the petition registry's, and it is
        // [`crate::session::service_picker_round`] that lowers a picker whose
        // obligation has gone. `retire_stale` running against a raised picker
        // must therefore report "nothing to retire" rather than reading a
        // missing petition route as a dead card.
        let Some(current) = self.raised_petition() else {
            return false;
        };
        if petitions.pending_route(current).is_some() {
            return false;
        }
        self.lower(petitions, surface);
        true
    }

    /// **Restart the guard interval, because the card just became visible.**
    ///
    /// [`GUARD_INTERVAL`] exists so a press already travelling toward the
    /// screen when a prompt appears cannot commit a grant the human never read.
    /// It runs from `raised_at` — which is correct exactly while "raised" and
    /// "visible" mean the same thing. **Two things now make them come apart,
    /// and the embedder must call this for both.**
    ///
    /// 1. **The lock screen** (WS-E.2.2), which composites an OPAQUE cover over
    ///    the card. A prompt raised while the session is locked spends its whole
    ///    guard behind that cover. The human comes back, unlocks, sees a card
    ///    for the first time — and the first pointer press commits it, with a
    ///    guard that expired minutes ago in a frame nobody could see.
    ///    `LockGate` being outermost keeps the prompt *unanswerable* while
    ///    locked, which is why this one was never a live clickjack; it does not
    ///    make the card *visible*, which is what the guard is actually about.
    /// 2. **A seat pause** — a VT switch on the bare-metal backend (WS-E.3.3,
    ///    D-030(5)). This one is produced entirely outside the core, so nothing
    ///    in the loop can decline it, and it is **worse than the lock in the
    ///    half the lock covers**: a paused session's grab is untouched, so a
    ///    press armed on Allow before the switch survives it, and `commit`
    ///    re-checks only the last *physical* pointer position, which a pause
    ///    does not reset. Without this call the release after the
    ///    switch back commits a decision armed on a card that spent its guard on
    ///    somebody else's VT. That *is* a live clickjack, and it is why this
    ///    method has a second call site.
    ///
    /// So the embedder calls this on **every** transition from not-visible to
    /// visible: the lock lowering with a prompt still up
    /// ([`crate::session::service_lock_round`]), the seat giving the devices
    /// back ([`crate::session::resume_physical_seat`]), and the nested window
    /// getting the keyboard or coming out from under another one
    /// (`crate::backend::winit`).
    ///
    /// **Only the guard restarts**, on both paths: the petition's own
    /// `deadline` is deliberately untouched, since that bounds how long the
    /// human has to decide and neither a lock nor a VT switch buys them more of
    /// it. Refreshing it would also let a petitioner extend its own petition's
    /// life by inducing churn, and would break the invariant
    /// `a_grab_never_outlives_its_petitions_deadline` pins. (Issue #219's
    /// drafted decision 5 said "re-raise with a fresh deadline"; D-030(5)
    /// records why that was not taken.)
    pub fn restart_guard(&mut self, now: Instant) -> bool {
        match self.prompt.as_mut() {
            Some(prompt) => {
                prompt.raised_at = now;
                prompt.waiting_for_quiet = Some(now);
                // Anything armed under the stale guard is disarmed with it: a
                // press that landed while the card was hidden must not survive
                // into the visible round.
                //
                // **Both** presses, not just the choice row's. A panel slot
                // arms `Panel::pressed` (issue #346), and clearing only
                // `self.armed` left that one to commit on the first release
                // after the human came back. [`Panel::epoch`] cannot catch it:
                // its sole writer is the panel-refresh path, and a seat pause
                // refreshes nothing, so the stale stamp still matches. The
                // release goes through `disarm_slot` rather than a second
                // hand-written `pressed = None`, so the two cannot drift apart
                // again.
                self.armed = None;
                self.disarm_slot();
                true
            }
            None => false,
        }
    }

    /// **What currently holds the grab**, if anything — the question a raise
    /// guard is actually asking.
    ///
    /// (The sentence this doc block grew from was orphaned onto
    /// [`Self::restart_guard`] when that method was inserted above it in
    /// WS-E.2.2. Moved back in the same pass that gave `restart_guard` its
    /// second call site, and rewritten when the accessor split in three.)
    pub fn raised(&self) -> Option<Subject> {
        self.prompt.as_ref().map(|p| p.subject)
    }

    /// The petition whose card holds the grab — `None` while a **picker**
    /// holds it, which is not the same as `None` meaning nothing is up.
    ///
    /// Every caller has to decide which of the two it meant. That is the
    /// deliberate cost of deleting the single `armed_petition()` these three
    /// replaced: it answered "is a petition's card up" at sites that were
    /// asking "is the human's input seized", and the two stopped being the
    /// same question the moment a second subject existed.
    pub fn raised_petition(&self) -> Option<PetitionId> {
        match self.prompt.as_ref()?.subject {
            Subject::Petition(petition) => Some(petition),
            Subject::Designation(_) | Subject::Grants => None,
        }
    }

    /// The designation whose picker holds the grab, if one does.
    pub fn raised_designation(&self) -> Option<DesignationId> {
        match self.prompt.as_ref()?.subject {
            Subject::Designation(id) => Some(id),
            Subject::Petition(_) | Subject::Grants => None,
        }
    }

    /// Whether the grants panel holds the grab.
    pub fn raised_grants(&self) -> bool {
        self.raised() == Some(Subject::Grants)
    }

    /// **Raise a picker for `designation`**: seize physical input for it,
    /// on the ticket's own deadline.
    ///
    /// Refuses (`false`) when any prompt is already up, on
    /// [`Self::raise`]'s rule and for its reason: one prompt at a time is the
    /// property, and it is enforced here rather than trusted to the caller.
    ///
    /// # This raise composites nothing; [`Self::show_picker`] does
    ///
    /// [`Self::raise`] does five things at once so "visible", "input
    /// grabbed", "`consent_held` holds" and "the log says so" cannot drift
    /// apart. This one does exactly **one** of them — the grab — and the
    /// pixels arrive in a second call, because the two have different
    /// cadences: a designation is raised once and then *redrawn on every
    /// keystroke*, so folding the card into the raise would have meant a
    /// second, differently-shaped path for every redraw after the first.
    ///
    /// This used to be the whole story rather than half of it: for one
    /// release a raised picker was a seized keyboard with nothing on screen
    /// explaining it, because the panel type carried no strings and drawing
    /// attacker-influenced filenames on the trusted surface was a change that
    /// had to make its own argument first. [`super::PanelContent`] now makes
    /// that argument, in the type.
    ///
    /// # The second call is not yet made, so the seizure is still blind
    ///
    /// **State this plainly rather than let the paragraph above imply
    /// otherwise.** [`Self::show_picker`] exists, is tested, and is the only
    /// door to the pixels — and *nothing outside `crate::consent`'s own tests
    /// calls it*. `crate::session::service_picker_round` calls
    /// `raise_picker_for`, which calls this and stops; it never reaches for
    /// the card. So in a shipped binary a raised designation is, still, a
    /// seized keyboard with nothing behind it.
    ///
    /// What bounds that — now as before — is the `deadline` this copies: the
    /// backstop in [`Self::judge_parts`] stops consuming at it whatever else
    /// happens. Closing the gap is two calls in `crate::session`: one after
    /// this returns `true`, and one wherever a step changed what the human
    /// should be seeing.
    ///
    /// # The prompt it arms carries no choice rectangles, and cannot
    ///
    /// [`Answerable::Open`] is built with an empty button list and no panel,
    /// so [`Self::hit_test`] can find nothing and [`Self::commit`] has
    /// nothing to commit. A designation therefore cannot produce a
    /// [`Decision`] — not by a check, but because the geometry a decision
    /// would need does not exist. That matters: `Decision` names a
    /// `PetitionId`, and a designation has none.
    ///
    /// **A picker card really does paint buttons now, and this stays true.**
    /// They are Confirm and Cancel, and
    /// [`super::render::ButtonBox::as_choice`] returns `None` for both, so
    /// the narrowing that fills `Open::buttons` cannot admit them. The
    /// property is kept by the type rather than by this function continuing
    /// to pass an empty vector.
    pub fn raise_picker(
        &mut self,
        designation: DesignationId,
        deadline: Instant,
        now: Instant,
    ) -> bool {
        if let Some(current) = self.raised() {
            tracing::warn!(
                ?current,
                incoming = %designation,
                "refusing to raise a picker over a prompt that is already up"
            );
            return false;
        }
        self.arm_keyboard_card(Subject::Designation(designation), deadline, now);
        true
    }

    /// Seize physical input for a card the keyboard drives.
    fn arm_keyboard_card(&mut self, subject: Subject, deadline: Instant, now: Instant) {
        self.prompt = Some(ArmedPrompt {
            subject,
            // No card, so no centering: the hit tests below derive an origin
            // from this and every one of them misses, which is the same
            // fail-closed posture [`Self::new`]'s zero view takes.
            card: (0, 0),
            raised_at: now,
            waiting_for_quiet: Some(now),
            deadline,
            answerable: Answerable::Open(Open {
                buttons: Vec::new(),
                panel: None,
            }),
        });
        // A press held from before the card cannot arm anything of its:
        // arming requires a press this gate consumed.
        self.armed = None;
    }

    /// **Raise the grants panel** (P2.6.10, issue #194) until `deadline`.
    ///
    /// [`Self::raise_picker`]'s sibling, with its rules: refused while any
    /// card is up, no choice rectangle, and drawn by a second call
    /// ([`Self::show_grants`]).
    pub fn raise_grants(&mut self, deadline: Instant, now: Instant) -> bool {
        if let Some(current) = self.raised() {
            tracing::debug!(
                ?current,
                "not raising the grants panel: a card is already up"
            );
            return false;
        }
        self.arm_keyboard_card(Subject::Grants, deadline, now);
        true
    }

    /// Draw, or redraw, the raised grants panel. `true` when something
    /// visible changed; `false`, having drawn nothing, unless the panel holds
    /// the grab.
    pub fn show_grants(
        &mut self,
        content: crate::consent::GrantsContent,
        surface: &mut ConsentSurface,
    ) -> bool {
        self.raised_grants() && surface.show_grants(content)
    }

    /// Take the grants panel down and release the grab. A no-op while another
    /// card holds it, as [`Self::lower_picker`] is.
    pub fn lower_grants(&mut self, surface: &mut ConsentSurface) {
        if !self.raised_grants() {
            return;
        }
        surface.dismiss();
        self.prompt = None;
        self.grants_steps.clear();
        self.armed = None;
    }

    /// Keep the grants panel up until `deadline`, because the human just used
    /// it. No other card's deadline moves: theirs belong to whoever asked.
    pub fn extend_grants(&mut self, deadline: Instant) {
        if let Some(prompt) = self.prompt.as_mut() {
            if prompt.subject == Subject::Grants {
                prompt.deadline = deadline;
            }
        }
    }

    /// Whether the raised card is past its own deadline, so that it no longer
    /// holds the human's input.
    pub fn past_deadline(&self, now: Instant) -> bool {
        self.prompt.as_ref().is_some_and(|p| now >= p.deadline)
    }

    /// Drain the next step the human typed at the grants panel, oldest first.
    pub fn take_grants_step(&mut self) -> Option<PickerStep> {
        self.grants_steps.pop_front()
    }

    /// **Draw (or redraw) the raised picker's card** (P2.6.6, issue #190).
    ///
    /// The pixel half of [`Self::raise_picker`], and the one call an embedder
    /// would make to put a designation on screen: once straight after the
    /// raise, and again on every round in which a step changed what the human
    /// should be seeing. **No embedder in this tree makes it yet** — see
    /// [`Self::raise_picker`] — so every caller below is a test.
    /// `content` comes from
    /// [`crate::picker::session::PickerSession::card`], which derives it from
    /// the same `shown`/`cursor` a confirm settles from — so the highlight on
    /// screen and the row that would be handed over cannot be different rows.
    ///
    /// Refuses, and draws nothing, unless a **picker** holds the grab. A
    /// petition's card is not redrawable this way and must not be: its
    /// content is the ask, and an ask that changed under a human mid-decision
    /// is the hazard [`Self::refresh_panel`] and [`GUARD_INTERVAL`] exist for.
    ///
    /// Returns whether anything visible changed, so an embedder can skip a
    /// recomposite on an inert keystroke.
    ///
    /// # It does not re-snapshot geometry, because there is none to snapshot
    ///
    /// [`Self::refresh_panel`] pairs content with geometry in one call so the
    /// rectangles the grab hit-tests are the ones the renderer just painted.
    /// This deliberately does not, and the difference is
    /// [`Self::raise_picker`]'s: the armed prompt for a designation holds no
    /// buttons and no panel, so there is nothing to hit-test and nothing that
    /// could go stale. A picker is driven by the keyboard
    /// ([`crate::picker::keys`]) and the card's own rectangles are reported
    /// for the renderer's tests, not for a pointer.
    pub fn show_picker(
        &mut self,
        content: crate::consent::PickerContent,
        surface: &mut ConsentSurface,
    ) -> bool {
        if self.raised_designation().is_none() {
            return false;
        }
        surface.show_picker(content)
    }

    /// Take the picker down and release the grab, without touching the
    /// petition registry.
    ///
    /// [`Self::lower`]'s sibling for the subject that has no registry entry.
    /// Idempotent, and a no-op while a *petition* holds the grab — so a
    /// picker round cannot take somebody else's card down by accident.
    pub fn lower_picker(&mut self, surface: &mut ConsentSurface) {
        let Some(id) = self.raised_designation() else {
            return;
        };
        surface.dismiss();
        self.prompt = None;
        self.steps.retain(|(step_id, _)| *step_id != id);
        self.armed = None;
    }

    /// Drain the next picker step the human typed, oldest first.
    ///
    /// Returns the designation it was typed against beside the step, so the
    /// caller can refuse one that named a designation which has since been
    /// redeemed, expired or withdrawn — the fail-closed shape [`Decision`]
    /// and [`Navigation`] already have.
    pub fn take_step(&mut self) -> Option<(DesignationId, PickerStep)> {
        self.steps.pop_front()
    }

    /// Drain the next decision the human took, oldest first.
    pub fn take_decision(&mut self) -> Option<Decision> {
        self.decisions.pop_front()
    }

    /// Drain the next navigation the human made, oldest first.
    ///
    /// Separate from [`Self::take_decision`] and returning a separate type,
    /// so an embedder cannot handle one where it meant the other: a
    /// navigation grants nothing and resolves no petition, and the registry
    /// has no method that would accept it.
    pub fn take_navigation(&mut self) -> Option<Navigation> {
        self.navigations.pop_front()
    }

    /// Replace the raised card's panel and re-snapshot its geometry.
    ///
    /// The embedder's half of navigation: it drains a [`Navigation`], decides
    /// what the panel should now show, and calls this once per round with the
    /// result. Content and geometry move together in one call, so the
    /// rectangles this grab hit-tests are always the ones the renderer just
    /// painted — [`super::render::ChoiceBox`]' property, kept for slots.
    ///
    /// Returns what actually happened; see [`Applied`]. In particular a
    /// refresh does **not** restart [`GUARD_INTERVAL`]: the panel's height is
    /// a constant, so the card cannot resize, its origin cannot move and the
    /// choice row stays where it was. Nothing the human might be reaching for
    /// has moved, so restarting the guard would punish them for scrolling.
    /// What a refresh *does* invalidate is an in-flight press on the panel
    /// itself, through [`Panel::epoch`] — because the slot under the finger
    /// may now mean something else.
    ///
    /// `false`-ish outcomes are ordinary: no prompt, an answered one, or a
    /// card that drew no panel all yield [`Applied::Unchanged`].
    pub fn refresh_panel(
        &mut self,
        content: PanelContent,
        surface: &mut ConsentSurface,
    ) -> Applied {
        // Nothing to refresh unless a panel is actually on screen.
        if self.open().and_then(|o| o.panel.as_ref()).is_none() {
            return Applied::Unchanged;
        }
        let before = self.prompt.as_ref().map(|p| p.card);
        if !surface.set_panel(content) {
            return Applied::Unchanged;
        }
        let Some(card) = surface.card() else {
            // The renderer returned nothing for content it just accepted.
            // Defence in depth, on `raise`'s own precedent.
            tracing::error!("panel refresh produced no card");
            return Applied::Unchanged;
        };
        if before != Some((card.width, card.height)) {
            // Unreachable while the panel's height is a constant. Refused
            // rather than applied: a resized card is a card whose Deny button
            // may have moved under a finger, which is precisely what the
            // fixed height exists to make impossible.
            tracing::error!(
                ?before,
                after = ?(card.width, card.height),
                "panel refresh would have resized the consent card; refused"
            );
            return Applied::Reshaped;
        }
        let Some(slots) = card.panel.clone() else {
            tracing::error!("panel refresh produced a card with no panel");
            return Applied::Unchanged;
        };
        let Some(open) = self.open() else {
            return Applied::Unchanged;
        };
        let Some(panel) = open.panel.as_mut() else {
            return Applied::Unchanged;
        };
        panel.slots = slots;
        panel.epoch = panel.epoch.wrapping_add(1);
        Applied::Redrawn
    }

    /// **Test seam.** Push a decision into the queue as if a physical click
    /// had produced it.
    ///
    /// The click-to-decision path — hit test, guard interval, press-arms /
    /// release-commits, the origin check that stops an agent answering its own
    /// prompt — is exhaustively covered by this module's own tests, which
    /// drive [`Self::judge_parts`] with real events. This seam exists for the
    /// *session*-level orchestration instead: it lets
    /// [`crate::session::service_consent_round`]'s drive
    /// (drain → `resolve_human` → `deliver` → lower → raise-next) be exercised
    /// end to end over the wire without a display or an input device, which no
    /// runner in CI has.
    ///
    /// # Why the `consent-injector` build shares it (issue #138)
    ///
    /// The out-of-process gate (`tests/integration/test_real_consent.py`)
    /// needs the same thing one process boundary further out: a real
    /// `vitrind` raising a real prompt over a real app, answered by something
    /// that is not a mouse. Its socket source
    /// ([`crate::backend::headless`]) lands here and nowhere else, so the
    /// injected answer is drained, validated and applied by the *production*
    /// path — [`crate::session::service_consent_round`] →
    /// [`PetitionRegistry::resolve_human`] — rather than by a second
    /// decision path of its own. **Enqueuing is deliberately all this does:**
    /// it confers nothing, decides nothing, and a decision naming a petition
    /// that has since timed out or been withdrawn is refused `NotPending` at
    /// the registry exactly as a slow human's click is (see [`Decision`]).
    #[cfg(any(test, feature = "consent-injector"))]
    pub(crate) fn queue_decision(&mut self, decision: Decision) {
        self.decisions.push_back(decision);
    }

    /// **Test seam.** Push a picker step into the queue as if a physical key
    /// press had produced it.
    ///
    /// [`Self::queue_decision`]'s sibling, on identical terms and with the
    /// identical claim: **enqueuing is all it does.** It decodes nothing,
    /// decides nothing, opens nothing, and a step naming a designation that
    /// has since been redeemed or expired is dropped by
    /// [`crate::session::service_picker_round`] exactly as a slow human's
    /// keystroke is.
    ///
    /// It deliberately takes a [`PickerStep`] rather than a keysym: the
    /// decode table is layout-invariant and exhaustively unit-tested next
    /// door, and a channel that spelled keysyms would be a second place to
    /// get `Escape` wrong.
    #[cfg(any(test, feature = "consent-injector"))]
    pub(crate) fn queue_step(&mut self, id: DesignationId, step: PickerStep) {
        self.push_step(id, step);
    }

    /// [`Self::queue_step`] for the grants panel.
    #[cfg(any(test, feature = "consent-injector"))]
    pub(crate) fn queue_grants_step(&mut self, step: PickerStep) {
        self.push_grants_step(step);
    }

    /// Judge one intake event: the whole grab policy, in one place.
    ///
    /// Takes the whole [`SeatInput`] rather than `(origin, kind)`, and that
    /// is the point: [`crate::input::SeatInput::physical`] is private to
    /// `crate::input` so that intake is the only place a physical origin
    /// tag can be minted, and a `pub fn judge(origin, kind)` on a type the
    /// backend holds an `Rc` to handed that tag back to anyone — letting
    /// any module in the core drive a consent decision without going
    /// through intake at all. The trust boundary this module exists to
    /// enforce should be held by visibility, not by a comment saying who
    /// the only caller is. This module's own tests still model a physical
    /// event by calling the *private* [`Self::judge_parts`] directly, which
    /// is the accommodation [`crate::input::PhysicalPresenceMap::note`] makes
    /// too — the difference is that it is no longer part of the surface any
    /// other module can reach.
    ///
    /// `now` is the dispatch turn's injected instant ([`crate::grants`]'
    /// clock discipline), carried in by [`ConsentGate`]'s shared clock cell
    /// because the hook trait deliberately holds no clock. Two policies
    /// need it: the guard interval, and the deadline backstop.
    pub fn judge(&mut self, input: &SeatInput, now: Instant) -> Gate {
        self.judge_parts(input.origin(), input.kind(), now)
    }

    /// [`Self::judge`]'s body, split out so this module's tests can supply
    /// an origin tag directly. Private: outside `crate::consent::grab` the
    /// only way in is [`Self::judge`], which demands a [`SeatInput`] that
    /// only intake can have tagged physical.
    fn judge_parts(&mut self, origin: Origin, kind: &SeatInputKind, now: Instant) -> Gate {
        // Where the human's pointer is, recorded before any grab decision
        // and whether or not a prompt is up: it is a physical fact, and a
        // prompt raised long after the last motion must still know where
        // the cursor sits. (The router keeps its own copy for its own
        // hit-testing, for the same reason and with the same wording.)
        if origin == Origin::Physical {
            if let SeatInputKind::Motion { x, y } = kind {
                self.pointer = Some((*x, *y));
            }
        }

        // Copied out rather than held by reference: everything below may
        // need `&mut self` (arming, committing), and the three facts a
        // judgement needs from the prompt are three `Copy` scalars.
        let Some((subject, raised_at, deadline)) = self
            .prompt
            .as_ref()
            .map(|p| (p.subject, p.raised_at, p.deadline))
        else {
            return Gate::Deliver;
        };
        // The deadline backstop (module docs). Past its own deadline the
        // subject is dead or about to be -- a petition past its consent
        // timeout, a designation past its ticket's -- and no missed `lower`
        // may cost the human the use of their machine: the grab stops
        // consuming and stops deciding. `self.prompt` is deliberately NOT
        // cleared -- `lower` still owes the registry a `mark_prompt_hidden`
        // for a petition, and `retire_stale` still owes the screen a
        // `dismiss`; forgetting which subject is up here would strand both.
        //
        // **This is also the whole bound on a raised picker's input seizure**
        // (see [`Self::raise_picker`]), which draws nothing: a picker whose
        // round stopped running stops eating the human's keyboard here, at
        // the ledger's own deadline, without any second clock.
        if now >= deadline {
            self.armed = None;
            return Gate::Deliver;
        }

        // Agent input is the chokepoint's business, not the router's
        // (module docs: consuming it here would silently overturn an
        // authority decision the core just made). THIS CHECK IS THE WHOLE
        // "an agent cannot answer its own prompt" property -- it must stay
        // above the match, and a refactor that lets emulated events fall
        // through while still returning `Deliver` is a grant an agent
        // writes for itself.
        if origin != Origin::Physical {
            return Gate::Deliver;
        }

        match kind {
            SeatInputKind::Button {
                button,
                state: ButtonState::Pressed,
            } => {
                // The guard interval (module docs): a press that arrives
                // before the human could have read the card arms nothing.
                // Still consumed -- it does not reach the app either.
                if self.happened(now).saturating_duration_since(raised_at) < GUARD_INTERVAL {
                    tracing::debug!(
                        ?subject,
                        "press ignored inside the consent prompt's guard interval"
                    );
                    self.armed = None;
                    // The panel is inside the same guard, deliberately: a
                    // press that arrived before the human could have read the
                    // card arms nothing on it either. A navigable card is
                    // still a card that just appeared.
                    self.disarm_slot();
                } else {
                    self.armed = self.hit_test().map(|choice| (*button, choice));
                    self.arm_slot(*button);
                }
                Gate::Consume
            }
            SeatInputKind::Button {
                button,
                state: ButtonState::Released,
            } => {
                self.commit(*button);
                // Hold-until-release (module docs): always delivered, and
                // safe because the router drops any release whose press it
                // did not deliver.
                Gate::Deliver
            }
            // Key releases join button releases in the hold-until-release
            // exception: the app may be holding this key from before the
            // prompt, and the router's per-keysym pairing drops the release
            // if it is not. Consuming it would latch a modifier in a
            // confined app for as long as the human keeps using it.
            SeatInputKind::Key {
                state: KeyState::Released,
                ..
            } => Gate::Deliver,
            // A gesture's end joins them, and for the identical reason
            // (WS-E.4.2, issue #222): the app may have been mid-pinch when
            // this card went up, and the router delivers an end only if it
            // delivered that gesture's own begin — so this can leak nothing,
            // while consuming it would leave the app accumulating a gesture
            // with no end ever coming, which no later drain can repair.
            SeatInputKind::GestureEnd { .. } => Gate::Deliver,
            // Motion, scroll, key presses — and text, which physical intake
            // never produces but which would be human-aimed if it ever did.
            // Relative motion and a gesture's begin and updates join them:
            // a human answering a consent card is not driving the app, and a
            // consumed begin starts nothing, so its updates and its end are
            // dropped by the router's own pairing rather than needing a rule
            // here.
            // Motion and scroll navigate a panel, when the raised card drew
            // one. Both still `Consume` in every case, exactly as before:
            // `a_raised_prompt_consumes_every_physical_event_except_releases`
            // holds unedited, and a card with no panel takes neither branch.
            SeatInputKind::Motion { .. } => {
                self.navigate_hover(subject);
                Gate::Consume
            }
            SeatInputKind::Scroll { axis, value120 } => {
                self.navigate_scroll(subject, *axis, *value120);
                Gate::Consume
            }
            // **A key press drives a picker, and answers no petition.**
            //
            // Both halves are load-bearing and both stay true here. The verdict
            // is `Gate::Consume` in every case, exactly as it was, so
            // `a_raised_prompt_consumes_every_physical_event_except_releases`
            // and `no_key_answers_the_prompt` hold unedited: nothing below can
            // queue a [`Decision`], and a *petition* subject takes no branch at
            // all.
            //
            // A picker listens only once the keyboard has been quiet for the
            // guard interval ([`Self::keyboard_went_quiet`]): a line being
            // typed at the app when the card appeared must not become its
            // filter and its confirm. `Return` is a confirm, and a confirm
            // mints a descriptor.
            //
            // Escape decodes to nothing ([`crate::picker::keys`]) and that is
            // the decision, not an omission: it belongs to the dead-man chord,
            // whose watcher rides `observe` and sees it whatever this returns.
            SeatInputKind::Key {
                state: KeyState::Pressed,
                keysym,
                ..
            } => {
                if !matches!(subject, Subject::Petition(_)) {
                    if !self.keyboard_went_quiet(now) {
                        tracing::debug!(
                            ?subject,
                            "key ignored: the keyboard has not been quiet since the card appeared"
                        );
                    } else if let Some(step) = decode_picker_key(*keysym) {
                        match subject {
                            Subject::Petition(_) => {}
                            Subject::Designation(id) => self.push_step(id, step),
                            Subject::Grants => self.push_grants_step(step),
                        }
                    }
                }
                Gate::Consume
            }
            // Text and a reveal, which physical intake never produces but which
            // would be human-aimed if it ever did. Relative motion and a gesture's
            // begin and updates join it: a human answering a consent card is
            // not driving the app, and a consumed begin starts nothing, so its
            // updates and its end are dropped by the router's own pairing
            // rather than needing a rule here. (Key **presses** left this arm
            // at P2.6.6 and are handled above; key **releases** were always
            // separate, in the hold-until-release exception.)
            //
            // **No key navigates a panel, and that is settled policy rather
            // than an omission** (module docs: no key answers a prompt, and
            // Escape belongs to the dead-man chord). A navigable card is
            // pointer-driven for the same reason a prompt is, and the
            // keyboard-accessibility gap the module docs already record as
            // "deferred rather than half-built" is widened by exactly
            // nothing here: a human who cannot answer a card could not
            // navigate one either. Closing it is one design task for both.
            //
            // Exhaustive by intent: a new input kind must be classified
            // here rather than defaulting to reaching the app mid-prompt.
            SeatInputKind::Text { .. }
            | SeatInputKind::RevealNode { .. }
            | SeatInputKind::RelativeMotion { .. }
            | SeatInputKind::GestureBegin { .. }
            | SeatInputKind::GestureSwipeUpdate { .. }
            | SeatInputKind::GesturePinchUpdate { .. } => Gate::Consume,
        }
    }

    /// Judge one key press against a picker's guard: whether the keyboard has
    /// been quiet for [`GUARD_INTERVAL`] since the picker appeared.
    ///
    /// A press that comes too early starts the wait again. One that does not
    /// ends it for this card, so the human then types at any speed.
    fn keyboard_went_quiet(&mut self, now: Instant) -> bool {
        let pressed = self.happened(now);
        let Some(prompt) = self.prompt.as_mut() else {
            return false;
        };
        let quiet = prompt
            .waiting_for_quiet
            .is_none_or(|since| pressed.saturating_duration_since(since) >= GUARD_INTERVAL);
        prompt.waiting_for_quiet = (!quiet).then_some(now);
        quiet
    }

    /// Arm a panel press against the slot under the pointer, stamped with the
    /// content epoch it was armed in.
    fn arm_slot(&mut self, button: u32) {
        let landed = self.slot_hit_test();
        let Some(open) = self.open() else { return };
        let Some(panel) = open.panel.as_mut() else {
            return;
        };
        panel.pressed = landed.map(|slot| (button, slot, panel.epoch));
    }

    /// Drop any armed panel press.
    fn disarm_slot(&mut self) {
        if let Some(open) = self.open() {
            if let Some(panel) = open.panel.as_mut() {
                panel.pressed = None;
            }
        }
    }

    /// **Test seam.** Give the raised prompt a panel, as if the petition it
    /// was built from had asked for one.
    ///
    /// This exists because the production path *cannot* produce a panelled
    /// card and that is the honest state of the tree:
    /// [`PetitionRegistry::prompt_content`] writes `panel: None` at its only
    /// construction site, so no petition can raise a navigable prompt until
    /// the surface that has something to browse — the core-drawn file picker,
    /// P2.6.6 / issue #190 — exists to build one.
    ///
    /// So the navigation tests below drive a card that no deployment can
    /// currently raise. That is stated rather than hidden: they prove the
    /// mechanism, and they are **not** evidence that anything reaches it.
    /// The seam is `#[cfg(test)]` so it cannot become that reach by
    /// accident, on the precedent of [`super::ConsentSurface::show_for_test`].
    #[cfg(test)]
    fn give_panel_for_test(&mut self, surface: &mut ConsentSurface, panel: PanelContent) {
        let mut content = surface.prompt.clone().expect("a prompt is up");
        content.panel = Some(panel);
        surface.show(content);
        let card = surface.card().expect("the panelled card rasterizes");
        let prompt = self.prompt.as_mut().expect("a prompt is up");
        prompt.card = (card.width, card.height);
        prompt.answerable = Answerable::Open(Open {
            buttons: card.buttons.clone(),
            panel: card.panel.clone().map(Panel::new),
        });
    }

    /// **Test accessor.** The choice rectangles of the raised prompt, while
    /// it is still answerable.
    ///
    /// Exists so this module's tests can assert on geometry without reaching
    /// through [`Answerable`] at three call sites — and so that reaching for
    /// the buttons of an *answered* prompt reads as `None` in a test exactly
    /// as it does in production, rather than as a field that happens to still
    /// hold stale rectangles.
    #[cfg(test)]
    fn buttons(&self) -> Option<&[ChoiceBox]> {
        match self.prompt.as_ref()?.answerable {
            Answerable::Open(ref open) => Some(&open.buttons),
            Answerable::Answered => None,
        }
    }

    /// The open state of the raised prompt, if there is one and it is still
    /// answerable.
    fn open(&mut self) -> Option<&mut Open> {
        match self.prompt.as_mut()?.answerable {
            Answerable::Open(ref mut open) => Some(open),
            Answerable::Answered => None,
        }
    }

    /// Queue a navigation, dropping the oldest if the embedder has stopped
    /// draining.
    ///
    /// An **activation is never dropped silently**: it is the one step that
    /// stands for a deliberate act, so a full queue drops older steps to make
    /// room and says so in the log. Hovers and scrolls are safe to lose
    /// because the newest is the truth.
    fn push_navigation(&mut self, nav: Navigation) {
        if self.navigations.len() >= MAX_NAVIGATIONS {
            let dropped = self.navigations.pop_front();
            tracing::warn!(
                subject = ?nav.subject,
                ?dropped,
                "consent navigation queue is full; the embedder is not draining it"
            );
        }
        self.navigations.push_back(nav);
    }

    /// Queue a picker step, dropping the oldest if the embedder has stopped
    /// draining.
    ///
    /// Bounded on [`Self::push_navigation`]'s terms and with its warning,
    /// but the loss is **not** as harmless: unlike a hover, every picker
    /// step is a deliberate act, and a dropped `Confirm` is a human whose
    /// keypress did nothing. Reaching this bound means an embedder that
    /// stopped running [`crate::session::service_picker_round`] while a
    /// picker is up, which the deadline backstop then ends in refusal — the
    /// fail-closed direction, and the reason dropping is preferred to
    /// growing without limit.
    fn push_step(&mut self, id: DesignationId, step: PickerStep) {
        if self.steps.len() >= MAX_PICKER_STEPS {
            let dropped = self.steps.pop_front();
            tracing::warn!(
                %id,
                ?dropped,
                "picker step queue is full; the embedder is not draining it"
            );
        }
        self.steps.push_back((id, step));
    }

    /// Queue a step for the grants panel, on [`Self::push_step`]'s terms.
    fn push_grants_step(&mut self, step: PickerStep) {
        if self.grants_steps.len() >= MAX_PICKER_STEPS {
            let dropped = self.grants_steps.pop_front();
            tracing::warn!(
                ?dropped,
                "grants panel step queue is full; the embedder is not draining it"
            );
        }
        self.grants_steps.push_back(step);
    }

    /// Update the panel's hover from the pointer's current position.
    fn navigate_hover(&mut self, subject: Subject) {
        let Some(slot) = self.slot_hit_test() else {
            // No panel, or no pointer: nothing to report. A card with no
            // panel takes this path on every motion and does nothing, which
            // is what keeps the one-shot prompt bit-for-bit unchanged.
            let Some(open) = self.open() else { return };
            let Some(panel) = open.panel.as_mut() else {
                return;
            };
            if panel.hover.take().is_some() {
                self.push_navigation(Navigation {
                    subject,
                    step: Step::Hover(None),
                });
            }
            return;
        };
        let Some(open) = self.open() else { return };
        let Some(panel) = open.panel.as_mut() else {
            return;
        };
        if panel.hover == Some(slot) {
            return;
        }
        panel.hover = Some(slot);
        self.push_navigation(Navigation {
            subject,
            step: Step::Hover(Some(slot)),
        });
    }

    /// Accumulate scroll and emit whole detents.
    ///
    /// Horizontal scroll is ignored: the panel is a vertical list, and a
    /// sideways wheel on a card that scrolls one way should do nothing rather
    /// than something surprising.
    ///
    /// `value120` is the kernel's 120-units-per-detent convention, so the
    /// accumulator is exact integer arithmetic and a high-resolution wheel
    /// emits one step per detent rather than one per fractional event.
    fn navigate_scroll(&mut self, subject: Subject, axis: Axis, value120: i32) {
        if !matches!(axis, Axis::Vertical) {
            return;
        }
        let Some(open) = self.open() else { return };
        let Some(panel) = open.panel.as_mut() else {
            return;
        };
        // Saturating: a wheel cannot legitimately deliver enough in one
        // session to overflow, and a hostile driver must not be able to wrap
        // this into a step in the opposite direction.
        panel.accum = panel.accum.saturating_add(value120);
        let steps = panel.accum / SCROLL_DETENT;
        if steps == 0 {
            return;
        }
        panel.accum -= steps * SCROLL_DETENT;
        let steps = steps.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.push_navigation(Navigation {
            subject,
            step: Step::Scroll(steps),
        });
    }

    /// Which panel slot the human's pointer is over, if any.
    ///
    /// The panel's twin of [`Self::hit_test`], and it derives the card's
    /// origin the same way, from the current view size — so neither can hold
    /// a stale position.
    fn slot_hit_test(&self) -> Option<u16> {
        let prompt = self.prompt.as_ref()?;
        let Answerable::Open(ref open) = prompt.answerable else {
            return None;
        };
        let panel = open.panel.as_ref()?;
        let (px, py) = self.pointer?;
        let (ox, oy) = centered(prompt.card.0, prompt.card.1, self.view.0, self.view.1);
        let cx = card_local(px, ox)?;
        let cy = card_local(py, oy)?;
        panel
            .slots
            .iter()
            .find(|s| s.rect.contains(cx, cy))
            .map(|s| s.index)
    }

    /// Commit the armed decision if `button`'s release still lands on the
    /// choice its press armed. Any mismatch — a different button code, the
    /// pointer slid off, nothing armed at all — disarms without deciding,
    /// which is the "slide off to cancel" affordance the module docs
    /// justify.
    fn commit(&mut self, button: u32) {
        // The panel's press first, and it never produces a decision: an
        // activation is a navigation. Runs before the choice arm because the
        // two are disjoint by geometry -- a slot and a button cannot both
        // contain the pointer -- so ordering decides nothing, and putting the
        // non-granting one first keeps the granting one last in the file.
        self.commit_slot(button);

        let Some((armed_button, armed_choice)) = self.armed.take() else {
            return;
        };
        if armed_button != button || self.hit_test() != Some(armed_choice) {
            return;
        }
        // Everything fallible is above this line. From here the transition is
        // one infallible assignment: `Answered` drops the rectangles a second
        // decision would have to hit, so there is no flag to check and no
        // window in which `self.prompt` is absent.
        let Some(prompt) = self.prompt.as_mut() else {
            return;
        };
        if matches!(prompt.answerable, Answerable::Answered) {
            return;
        }
        prompt.answerable = Answerable::Answered;
        // Unreachable for a designation, and by construction rather than by
        // this check: [`Self::raise_picker`] arms an `Open` with no buttons,
        // so `hit_test` above already returned `None` and `self.armed` could
        // never have been set. The match is what makes that a compile-time
        // fact -- a `Decision` names a `PetitionId`, and a designation has
        // none to give it.
        let Subject::Petition(petition) = prompt.subject else {
            return;
        };
        self.decisions.push_back(Decision {
            petition,
            choice: armed_choice,
        });
    }

    /// Commit a panel press if its release still lands on the slot it armed,
    /// against content that has not changed since.
    ///
    /// The epoch check is the whole of the "content moved under a resting
    /// finger" defence: a press armed against one listing must not activate
    /// a slot that now means something else. See [`Panel::epoch`].
    fn commit_slot(&mut self, button: u32) {
        let landed = self.slot_hit_test();
        let Some(open) = self.open() else { return };
        let Some(panel) = open.panel.as_mut() else {
            return;
        };
        let Some((armed_button, armed_slot, armed_epoch)) = panel.pressed.take() else {
            return;
        };
        let current_epoch = panel.epoch;
        let subject = match self.prompt.as_ref() {
            Some(prompt) => prompt.subject,
            None => return,
        };
        if armed_button != button || landed != Some(armed_slot) {
            // Slid off, or a different button: the "slide off to cancel"
            // affordance the choice row already has.
            return;
        }
        if armed_epoch != current_epoch {
            tracing::debug!(
                ?subject,
                slot = armed_slot,
                "panel press discarded: the listing changed between press and release"
            );
            return;
        }
        self.push_navigation(Navigation {
            subject,
            step: Step::Activate(armed_slot),
        });
    }

    /// Which choice the human's pointer is over, if any: view coordinates →
    /// card-local through the same centering the compositor draws with,
    /// then the renderer's own rectangles.
    ///
    /// `None` once the prompt is answered — not by a check, but because
    /// [`Answerable::Answered`] holds no rectangles to search.
    fn hit_test(&self) -> Option<Choice> {
        let prompt = self.prompt.as_ref()?;
        let Answerable::Open(ref open) = prompt.answerable else {
            return None;
        };
        let (px, py) = self.pointer?;
        let (ox, oy) = centered(prompt.card.0, prompt.card.1, self.view.0, self.view.1);
        let cx = card_local(px, ox)?;
        let cy = card_local(py, oy)?;
        open.buttons
            .iter()
            .find(|b| b.rect.contains(cx, cy))
            .map(|b| b.choice)
    }
}

/// One axis of view → card-local: floor the (possibly fractional, HiDPI)
/// pointer coordinate and subtract the card's origin.
///
/// `None` for a non-finite coordinate. `f64 as i32` saturates in Rust, but
/// maps NaN to `0` — which would place a garbage pointer at the card's
/// top-left corner and could *hit a button*. A consent decision must never
/// come out of arithmetic nobody meant, so it is rejected explicitly.
/// Saturation at the i32 bounds is fine and deliberate: a coordinate that
/// far out hits nothing.
fn card_local(view_coord: f64, origin: i32) -> Option<i32> {
    if !view_coord.is_finite() {
        return None;
    }
    Some((view_coord.floor() as i32).saturating_sub(origin))
}

/// The consent grab attached at the router's preemption hook point: the
/// consuming half ([`PreemptionHook::gate`]), wrapping an inner hook so the
/// other P1.7.x consumer stacks beside it.
///
/// Precedence is deliberate and documented: when the grab consumes, the
/// inner gate is **not** consulted. A prompt on screen is the highest-
/// priority preemption in the core — there is no policy that could
/// legitimately overrule "the human is deciding right now" and hand the
/// event to the app after all. The non-consuming `observe` tap is passed
/// through unconditionally in every case, which is what keeps P1.7.3's
/// revocation watcher working *while* a prompt grabs input.
pub(crate) struct ConsentGate<H: PreemptionHook> {
    grab: Rc<RefCell<ConsentGrab>>,
    /// The dispatch turn's instant, shared with the embedder that drives
    /// [`crate::input::InputRouter::route_physical`] — the shape the router's
    /// own presence record also uses for exactly this problem: the hook trait
    /// carries no clock, and the grab needs one for its guard interval and its
    /// deadline backstop. The embedder advances this cell to the same
    /// single-sample `now` the rest of the turn uses.
    now: Rc<Cell<Instant>>,
    inner: H,
}

impl<H: PreemptionHook> ConsentGate<H> {
    pub fn new(grab: Rc<RefCell<ConsentGrab>>, now: Rc<Cell<Instant>>, inner: H) -> Self {
        Self { grab, now, inner }
    }
}

impl<H: PreemptionHook> PreemptionHook for ConsentGate<H> {
    /// The grab is **session-wide**, and no hook is told which realm an event
    /// was addressed to (WS-E.1.6, [`crate::input::PreemptionHook`]) — so a
    /// prompt that consumed input for one realm and not another is not
    /// something this file could express if it wanted to.
    fn observe(&mut self, input: &SeatInput) {
        // Never consuming, never conditional: the tap must see the raw
        // event stream even while this gate is swallowing all of it.
        // P1.7.3's revocation watcher rides this, and a prompt on screen is
        // precisely when revocation matters most.
        self.inner.observe(input);
    }

    fn gate(&mut self, input: &SeatInput) -> Gate {
        match self.grab.borrow_mut().judge(input, self.now.get()) {
            Gate::Consume => Gate::Consume,
            Gate::Deliver => self.inner.gate(input),
        }
    }

    /// Forwarded, never answered here: this gate carries no attention signal
    /// of its own (WS-E.1.7). Being *outside*
    /// [`crate::attention::AttentionHook`] is the whole of decision 6 of issue
    /// #232 — while a prompt is up this gate consumes the chord, so an
    /// attention window cannot even open while the human is answering a
    /// security question, and a window opened *before* the prompt went up must
    /// still meet the chokepoint's `consent_held` at step 5b, which is judged
    /// strictly before the exemption.
    fn attention(
        &self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::attention::AttentionSignal>>> {
        self.inner.attention()
    }

    fn clipboard(
        &self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::clipboard::ClipboardSignal>>> {
        self.inner.clipboard()
    }

    fn screenshot(
        &self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::screenshot::ScreenshotSignal>>> {
        self.inner.screenshot()
    }

    fn grants_panel(
        &self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::grants_panel::chord::GrantsSignal>>> {
        self.inner.grants_panel()
    }

    fn backlight(
        &self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::backlight::BacklightSignal>>> {
        self.inner.backlight()
    }
}

#[cfg(test)]
mod tests {
    use vitrin_protocol::generated::vitrin_actuator_pointer::Axis;
    use vitrin_protocol::generated::vitrin_grant::{Persistence as WirePersistence, Verb};
    use vitrin_protocol::generated::vitrin_shim_seat::{GestureKind, GestureState};

    use super::*;
    use crate::consent::tests::PROMPT_IDENTITY;
    use crate::grants::PersistenceRung;
    use crate::identity::PrincipalIdentity;
    use crate::petitions::{
        Admission, ConsentPolicy, PetitionConfig, PetitionRegistry, PetitionRequest,
    };
    use crate::recorder::tests::scratch_recorder;

    const VIEW: (u32, u32) = (900, 700);
    const BTN_LEFT: u32 = 0x110;
    const BTN_RIGHT: u32 = 0x111;

    /// A recorder whose log this test does not read, for the many cases
    /// where `raise`'s own bookkeeping is not what is under test. The file
    /// and its directory are removed when the guard drops, so a suite that
    /// raises hundreds of prompts leaves nothing behind.
    struct Scratch {
        recorder: Recorder,
        path: std::path::PathBuf,
    }

    impl Scratch {
        fn new() -> Self {
            let (recorder, path) = scratch_recorder("consent-grab");
            Self { recorder, path }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            crate::recorder::tests::cleanup(&self.path);
        }
    }

    /// The instant every fixture prompt is raised at. Tests name times
    /// relative to it rather than sampling a clock, so the guard interval
    /// and the consent deadline are exercised deterministically instead of
    /// depending on how fast CI happens to be.
    fn t0() -> Instant {
        Instant::now()
    }

    /// A moment past the guard interval: when a click first counts.
    fn awake(t0: Instant) -> Instant {
        t0 + GUARD_INTERVAL
    }

    fn motion(x: f64, y: f64) -> SeatInputKind {
        SeatInputKind::Motion { x, y }
    }

    fn press(button: u32) -> SeatInputKind {
        SeatInputKind::Button {
            button,
            state: ButtonState::Pressed,
        }
    }

    fn release(button: u32) -> SeatInputKind {
        SeatInputKind::Button {
            button,
            state: ButtonState::Released,
        }
    }

    fn key(keysym: u32, state: KeyState) -> SeatInputKind {
        SeatInputKind::Key {
            source: crate::input::KeySource::Keysym,
            keysym,
            state,
        }
    }

    /// A grab with the fixture prompt up, shown at [`VIEW`], plus the
    /// registry the petition lives in, the surface it is drawn on, and the
    /// instant it was raised at.
    fn armed() -> (
        ConsentGrab,
        ConsentSurface,
        PetitionRegistry,
        PetitionId,
        Instant,
    ) {
        let (mut registry, petition) = pending_petition(WirePersistence::WhileRunning);
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        let mut grab = ConsentGrab::new();
        let t0 = t0();
        grab.set_view(VIEW);
        grab.raise(
            petition,
            t0,
            &mut registry,
            &mut surface,
            &mut Scratch::new().recorder,
        )
        .expect("the petition is pending");
        (grab, surface, registry, petition, t0)
    }

    /// One pending petition in a fresh interactive registry.
    fn pending_petition(persistence: WirePersistence) -> (PetitionRegistry, PetitionId) {
        let mut registry =
            PetitionRegistry::new(ConsentPolicy::Interactive, PetitionConfig::default());
        let connection = registry.register_connection();
        let realms = crate::realm::tests::registry_with(&["realm-0"]);
        let request = PetitionRequest {
            connection,
            identity: PrincipalIdentity::parse(PROMPT_IDENTITY).expect("fixture identity"),
            realm_name: "realm-0".into(),
            grant_wire_id: 10,
            consent_wire_id: 11,
            resource: String::new(),
            seen: None,
            verbs: Verb::OBSERVE | Verb::ACTUATE_POINTER | Verb::ACTUATE_TEXT,
            expiry_ms: 60_000,
            max_event_rate: 0,
            persistence,
            flags: 0,
        };
        let Admission::Pending { petition } =
            registry.admit(request, std::time::Instant::now(), &realms, false)
        else {
            panic!("an interactive petition must pend");
        };
        (registry, petition)
    }

    /// The center of the button offering `choice`, in view coordinates.
    fn center_of(grab: &ConsentGrab, choice: Choice) -> (f64, f64) {
        let prompt = grab.prompt.as_ref().expect("a prompt is up");
        let (ox, oy) = centered(prompt.card.0, prompt.card.1, VIEW.0, VIEW.1);
        let button = grab
            .buttons()
            .expect("the prompt is still answerable")
            .iter()
            .find(|b| b.choice == choice)
            .unwrap_or_else(|| panic!("the prompt offers {choice:?}"));
        (
            f64::from(ox + button.rect.x) + f64::from(button.rect.w) / 2.0,
            f64::from(oy + button.rect.y) + f64::from(button.rect.h) / 2.0,
        )
    }

    /// Click (press then release) at `(x, y)` with BTN_LEFT, at `now`.
    fn click(grab: &mut ConsentGrab, (x, y): (f64, f64), now: Instant) {
        grab.judge_parts(Origin::Physical, &motion(x, y), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
    }

    #[test]
    fn an_idle_grab_consumes_nothing() {
        let mut grab = ConsentGrab::new();
        let now = t0();
        grab.set_view(VIEW);
        for kind in [
            motion(10.0, 10.0),
            press(BTN_LEFT),
            release(BTN_LEFT),
            SeatInputKind::Scroll {
                axis: Axis::Vertical,
                value120: -120,
            },
            key(0xff1b, KeyState::Pressed),
        ] {
            assert_eq!(
                grab.judge_parts(Origin::Physical, &kind, now),
                Gate::Deliver
            );
        }
        assert!(grab.take_decision().is_none());
    }

    #[test]
    fn a_raised_prompt_consumes_every_physical_event_except_releases() {
        // "All physical input now routes exclusively to it" -- read
        // literally: motion (a hover side channel), scroll, and key
        // presses are all stopped, not just clicks. Releases -- button and
        // key alike -- are the one documented exception, and the router's
        // pairing is what makes that safe.
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let now = awake(t0);
        for kind in [
            motion(10.0, 10.0),
            press(BTN_LEFT),
            SeatInputKind::Scroll {
                axis: Axis::Vertical,
                value120: -120,
            },
            key(0xff0d, KeyState::Pressed),
            key(0xff1b, KeyState::Pressed), // Escape: consumed, decides nothing
            SeatInputKind::Text {
                text: "typed".into(),
            },
            // The version-2 classes (WS-E.4.2, issue #222). A delta is
            // motion by another name, and a gesture's begin and updates are
            // the human driving the app rather than answering the card.
            SeatInputKind::RelativeMotion {
                dx: 1.0,
                dy: 1.0,
                dx_unaccel: 1.0,
                dy_unaccel: 1.0,
            },
            SeatInputKind::GestureBegin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
            SeatInputKind::GestureSwipeUpdate { dx: 1.0, dy: 1.0 },
            SeatInputKind::GesturePinchUpdate {
                dx: 1.0,
                dy: 1.0,
                scale: 2.0,
                rotation: 0.0,
            },
        ] {
            assert_eq!(
                grab.judge_parts(Origin::Physical, &kind, now),
                Gate::Consume,
                "{kind:?} must not reach the app while a prompt is up"
            );
        }
        for kind in [
            release(BTN_LEFT),
            key(0xffe1, KeyState::Released),
            // A gesture's end joins the two releases, and consuming it would
            // be worse than consuming either: the app would accumulate the
            // pinch forever and no drain could repair it, because the router
            // clears its own record on a consumed end.
            SeatInputKind::GestureEnd {
                kind: GestureKind::Pinch,
                state: GestureState::Completed,
            },
        ] {
            assert_eq!(
                grab.judge_parts(Origin::Physical, &kind, now),
                Gate::Deliver,
                "hold-until-release: {kind:?} is paired and dropped by the router"
            );
        }
        assert!(
            grab.take_decision().is_none(),
            "no key and no stray click may decide a petition"
        );
    }

    #[test]
    fn a_key_release_is_never_consumed_so_no_modifier_latches_in_the_app() {
        // The keyboard half of hold-until-release. A prompt can appear
        // while the human holds Shift or Ctrl; consuming that key's release
        // would leave the confined app believing the modifier is still
        // down, silently rewriting every keystroke the human types
        // afterwards. The router pairs keys per keysym, so delivering the
        // release is safe: one whose press the grab consumed is dropped
        // there (proved through the real router in `crate::input`).
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let now = awake(t0);
        for keysym in [
            0xffe1, // Shift_L
            0xffe3, // Control_L
            0xffe9, // Alt_L
            0xff1b, // Escape -- P1.7.3's chord, and still not consumed on release
            0x0020, // space
        ] {
            assert_eq!(
                grab.judge_parts(Origin::Physical, &key(keysym, KeyState::Pressed), now),
                Gate::Consume,
                "a key PRESS during a prompt is aimed at something else"
            );
            assert_eq!(
                grab.judge_parts(Origin::Physical, &key(keysym, KeyState::Released), now),
                Gate::Deliver,
                "a key RELEASE must never be consumed: keysym {keysym:#x} would latch"
            );
        }
        assert!(grab.take_decision().is_none(), "no key answers the prompt");
    }

    #[test]
    fn no_key_answers_the_prompt() {
        // The settled keyboard decision, pinned so a later "just bind
        // Enter to the first button" cannot land quietly. Escape is
        // singled out because P1.7.3 claims it as the revocation chord:
        // it must mean nothing here.
        let (mut grab, _surface, _registry, petition, t0) = armed();
        let now = awake(t0);
        for keysym in [
            0xff0d, // Return
            0xff1b, // Escape -- reserved for P1.7.3's hold-Esc revocation
            0x0020, // space
            0xff09, // Tab
        ] {
            for state in [KeyState::Pressed, KeyState::Released] {
                grab.judge_parts(Origin::Physical, &key(keysym, state), now);
            }
        }
        assert!(grab.take_decision().is_none());
        assert_eq!(grab.raised_petition(), Some(petition));
    }

    #[test]
    fn clicking_allow_and_deny_yields_exactly_that_choice() {
        for choice in [
            Choice::Allow(PersistenceRung::WhileRunning),
            Choice::Allow(PersistenceRung::Once),
            Choice::Deny,
        ] {
            let (mut grab, _surface, _registry, petition, t0) = armed();
            let target = center_of(&grab, choice);
            click(&mut grab, target, awake(t0));
            assert_eq!(
                grab.take_decision(),
                Some(Decision { petition, choice }),
                "a click on {choice:?} must decide {choice:?}"
            );
            assert!(grab.take_decision().is_none(), "exactly one decision");
        }
    }

    #[test]
    fn a_click_inside_the_guard_interval_decides_nothing() {
        // The tapjacking / click-through defence (module docs). The agent
        // chooses when the prompt appears and the card is centred
        // deterministically, so a human whose pointer already rests where
        // Allow will be drawn must not grant by completing a click they
        // aimed at the application.
        for choice in [Choice::Allow(PersistenceRung::WhileRunning), Choice::Deny] {
            let (mut grab, _surface, _registry, petition, t0) = armed();
            let target = center_of(&grab, choice);

            // The instant the prompt appears: inert.
            click(&mut grab, target, t0);
            assert!(
                grab.take_decision().is_none(),
                "a click landing with the prompt must not decide {choice:?}"
            );
            // Still inside the interval: still inert.
            click(
                &mut grab,
                target,
                t0 + GUARD_INTERVAL - Duration::from_millis(1),
            );
            assert!(grab.take_decision().is_none(), "the guard is half-open");

            // ...and the prompt is fully answerable once the human has had
            // time to read it. The guard delays, it never disables.
            click(&mut grab, target, awake(t0));
            assert_eq!(grab.take_decision(), Some(Decision { petition, choice }));
        }
    }

    /// **A prompt hidden behind the lock screen gets its guard back when the
    /// human can finally see it** (WS-E.2.2 review).
    ///
    /// The guard runs from `raised_at`, which was correct while "raised" and
    /// "visible" meant the same thing. WS-E.2.2's lock composites an OPAQUE
    /// cover over the card, so a prompt raised while the session is locked
    /// spends its entire `GUARD_INTERVAL` behind that cover. Without
    /// [`ConsentGrab::restart_guard`] the human returns, unlocks, sees a card
    /// for the first time, and the very first press commits it — the guard
    /// having expired minutes earlier in frames nobody could look at.
    ///
    /// `LockGate` being outermost keeps the prompt *unanswerable* while locked,
    /// which is why this was never a live clickjack. It does not make the card
    /// *visible*, and visibility is what the guard is about.
    #[test]
    fn a_prompt_uncovered_by_an_unlock_gets_a_fresh_guard() {
        let (mut grab, _surface, _registry, petition, t0) = armed();
        let target = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));

        // Thirty seconds pass with the card hidden behind the lock -- sixty
        // times the guard, and deliberately still inside the petition's own
        // consent deadline, because past that the grab retires the prompt and
        // the test would be about expiry instead. Under the old rule the guard
        // is long gone by now and the next press would decide.
        let uncovered = t0 + Duration::from_secs(30);
        assert!(
            grab.restart_guard(uncovered),
            "there is a prompt up, so the guard must actually restart"
        );

        click(&mut grab, target, uncovered);
        assert!(
            grab.take_decision().is_none(),
            "the first press after an unlock must decide nothing: the human has only just \
             been shown the card, whatever the clock says about when it was raised"
        );

        // ...and it is answerable once they have had time to read it, from the
        // moment it became visible. The guard delays; it never disables.
        click(
            &mut grab,
            target,
            uncovered + GUARD_INTERVAL + Duration::from_millis(1),
        );
        assert_eq!(
            grab.take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Allow(PersistenceRung::WhileRunning)
            }),
            "the restarted guard must still expire, or an unlock would wedge the prompt"
        );

        // With no prompt up there is nothing to restart, and saying so is how
        // the embedder knows it did not silently no-op.
        let mut idle = ConsentGrab::new();
        assert!(
            !idle.restart_guard(uncovered),
            "no prompt, no guard to move"
        );
    }

    /// **A prompt that spanned a VT switch gets its guard back, and a press
    /// armed before the switch does not survive it** (WS-E.3.3, D-030(5)).
    ///
    /// Driven through [`crate::session::resume_physical_seat`], the production
    /// body of the bare-metal `ActivateSession` arm, rather than through
    /// [`ConsentGrab::restart_guard`] directly — because what was missing was
    /// never the method, it was a **second call site**. Until this landed
    /// `restart_guard` had exactly one caller (`service_lock_round`'s
    /// `Unlocked` arm), so a card raised before a switch away spent its whole
    /// guard on somebody else's VT and the first click on return committed it.
    ///
    /// A seat pause is strictly worse than the lock cover this method was
    /// written for, in the half the lock does not have. `LockGate` is
    /// outermost, so a covered prompt is *unanswerable* while it is up; a
    /// paused session's grab is untouched, and `commit` re-checks only the last
    /// **physical** pointer position, which a pause does not reset. So a press
    /// armed on Allow and held across the switch would be committed by its
    /// release afterwards. Both halves are asserted here.
    ///
    /// **What is deliberately NOT asserted: a refreshed deadline.** Issue
    /// #219's drafted decision 5 said "re-raise with a fresh deadline", which
    /// contradicts [`ConsentGrab::restart_guard`]'s own contract and would let
    /// a petitioner extend its own petition's life by inducing VT churn. Only
    /// the guard moves. D-030(5) records the correction.
    #[test]
    fn a_prompt_that_spanned_a_seat_pause_gets_a_fresh_guard_and_loses_its_armed_press() {
        let (grab, _surface, _registry, petition, t0) = armed();
        let target = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));
        let grab = std::cell::RefCell::new(grab);

        // The human presses Allow, then the VT switches away with the button
        // still down. `libinput_suspend` closes the devices, so no release can
        // arrive for the duration -- the press is simply still armed.
        let before_pause = awake(t0);
        grab.borrow_mut()
            .judge_parts(Origin::Physical, &motion(target.0, target.1), before_pause);
        grab.borrow_mut()
            .judge_parts(Origin::Physical, &press(BTN_LEFT), before_pause);

        // Thirty seconds on another VT -- sixty times the guard, and still
        // inside the petition's own consent deadline, so this test is about
        // visibility rather than about expiry.
        let back = before_pause + Duration::from_secs(30);
        assert!(
            crate::session::resume_physical_seat(&grab, back),
            "there is a prompt up, so the seat's return must actually restart its guard"
        );

        // 1. The armed press did not survive the switch: its release decides
        //    nothing, even though the pointer never moved.
        grab.borrow_mut()
            .judge_parts(Origin::Physical, &release(BTN_LEFT), back);
        assert!(
            grab.borrow_mut().take_decision().is_none(),
            "a press armed before the switch away committed after it: the human let go on a \
             card they had not looked at since another VT was on the panel"
        );

        // 2. ...and a fresh click still has to wait out the guard, measured
        //    from the moment the screen became this session's again.
        click(&mut grab.borrow_mut(), target, back);
        assert!(
            grab.borrow_mut().take_decision().is_none(),
            "the first press after the seat returns must decide nothing: whatever the clock \
             says about `raised_at`, the human has only just been shown this card again"
        );

        // 3. The guard delays; it never disables.
        let readable = back + GUARD_INTERVAL + Duration::from_millis(1);
        click(&mut grab.borrow_mut(), target, readable);
        assert_eq!(
            grab.borrow_mut().take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Allow(PersistenceRung::WhileRunning)
            }),
            "the restarted guard must still expire, or a VT switch would wedge the prompt"
        );

        // With no prompt up the seat's return has nothing to restart, and the
        // embedder is told so rather than silently no-opping.
        let idle = std::cell::RefCell::new(ConsentGrab::new());
        assert!(!crate::session::resume_physical_seat(&idle, back));
    }

    /// **A prompt that spanned an idle blank gets its guard back, and a press
    /// armed before the panel went dark does not survive it** (WS-E.4.3, issue
    /// #223).
    ///
    /// The sibling of the VT-switch test above, and the reason it is a separate
    /// test rather than a parameter is that the *frequency* is the whole
    /// difference: a VT switch is a gesture a human deliberately makes, while a
    /// blank is a **timer**. This makes "a card spent its guard on a screen
    /// nobody was looking at" a routine, unattended occurrence on an
    /// agent-first display server whose whole premise is that work continues
    /// while the human is away.
    ///
    /// It is worse than the lock cover `restart_guard` was originally written
    /// for, in exactly the way a seat pause is: `LockGate` is outermost, so a
    /// covered prompt is *unanswerable* while the lock is up — but a blank
    /// leaves the grab untouched, and `commit` re-checks only the last
    /// **physical** pointer position, which going dark does not reset. So the
    /// human's held press survives the dark and its release afterwards would
    /// grant.
    ///
    /// Driven through [`crate::session::screen_became_visible`] — the shared
    /// helper the blank's wake, the seat's activate arm and the lock's unlock
    /// arm all call — because what was missing was never the method, it was a
    /// **third** call site.
    #[test]
    fn a_prompt_that_spanned_an_idle_blank_gets_a_fresh_guard_and_loses_its_armed_press() {
        let (grab, _surface, _registry, petition, t0) = armed();
        let target = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));
        let grab = std::cell::RefCell::new(grab);

        // The human presses Allow and walks away with the button still down.
        // The idle timer fires, the cover goes up, the panel is powered off.
        let before_blank = awake(t0);
        grab.borrow_mut()
            .judge_parts(Origin::Physical, &motion(target.0, target.1), before_blank);
        grab.borrow_mut()
            .judge_parts(Origin::Physical, &press(BTN_LEFT), before_blank);

        // Thirty seconds dark -- sixty times the guard, and still inside the
        // petition's own consent deadline, so this test is about visibility
        // rather than about expiry.
        let woke = before_blank + Duration::from_secs(30);
        assert!(
            crate::session::screen_became_visible(&grab, woke),
            "there is a prompt up, so the wake must actually restart its guard"
        );

        // 1. The armed press did not survive the blank: its release decides
        //    nothing, even though the pointer never moved.
        grab.borrow_mut()
            .judge_parts(Origin::Physical, &release(BTN_LEFT), woke);
        assert!(
            grab.borrow_mut().take_decision().is_none(),
            "a press armed before the panel went dark committed after it: the human let go on \
             a card they had not been able to see since the screen powered down"
        );

        // 2. ...and a fresh click still has to wait out the guard, measured
        //    from the moment the panel came back.
        click(&mut grab.borrow_mut(), target, woke);
        assert!(
            grab.borrow_mut().take_decision().is_none(),
            "the first press after the screen wakes must decide nothing: the human has only \
             just been shown this card again"
        );

        // 3. The guard delays; it never disables.
        let readable = woke + GUARD_INTERVAL + Duration::from_millis(1);
        click(&mut grab.borrow_mut(), target, readable);
        assert_eq!(
            grab.borrow_mut().take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Allow(PersistenceRung::WhileRunning)
            }),
            "the restarted guard must still expire, or a blank would wedge the prompt"
        );

        // With no prompt up a wake has nothing to restart, and the embedder is
        // told so rather than silently no-opping.
        let idle = std::cell::RefCell::new(ConsentGrab::new());
        assert!(!crate::session::screen_became_visible(&idle, woke));
    }

    #[test]
    fn the_guard_interval_is_measured_from_the_press_not_the_release() {
        // A press inside the guard arms nothing, so its release -- however
        // late -- commits nothing. Otherwise an in-flight click could be
        // "completed" by simply holding the button past the interval,
        // which is the same grant with an extra step.
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let allow = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));

        grab.judge_parts(Origin::Physical, &motion(allow.0, allow.1), t0);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), t0);
        grab.judge_parts(
            Origin::Physical,
            &release(BTN_LEFT),
            t0 + Duration::from_secs(5),
        );
        assert!(
            grab.take_decision().is_none(),
            "a press the guard rejected cannot be committed by a late release"
        );
    }

    /// **A raised prompt consumes the attention chord before the attention
    /// hook ever sees it** (WS-E.1.7 decision 6, the `ConsentGate`-outside
    /// half).
    ///
    /// Driven through the real stack shape the nested backend builds —
    /// `ConsentGate<AttentionHook<NoopHook>>`, minus the dead-man watcher,
    /// which sits between them and is irrelevant to this claim — so "the
    /// window cannot even open while a prompt is up" is a property of the
    /// stacking order rather than of a check inside the attention module.
    /// Reverting `ConsentGate::gate`'s short-circuit, or moving the attention
    /// hook outside this one, turns this red.
    #[test]
    fn a_raised_prompt_consumes_the_attention_chord_before_the_hook_sees_it() {
        use crate::attention::{AttentionChord, AttentionHook, AttentionSignal, DEFAULT_CHORD};
        use crate::input::{Gate, NoopHook, PreemptionHook};
        use vitrin_protocol::generated::vitrin_shim_seat::KeyState;

        let (grab, _surface, _registry, _petition, t0) = armed();
        let chord = AttentionChord::parse(DEFAULT_CHORD).expect("the default chord parses");
        let signal = Rc::new(RefCell::new(AttentionSignal::new(chord)));
        let now = Rc::new(Cell::new(t0));
        let mut stack = ConsentGate::new(
            Rc::new(RefCell::new(grab)),
            Rc::clone(&now),
            AttentionHook::new(Rc::clone(&signal), Rc::clone(&now), NoopHook),
        );

        // The human's real chord press, through the production intake.
        let pressed = crate::input::physical_key(chord.evdev(), None, KeyState::Pressed);
        assert_eq!(
            pressed.len(),
            1,
            "fixture: the chord survives the intake table"
        );
        assert_eq!(stack.gate(&pressed[0]), Gate::Consume);
        assert!(
            signal.borrow_mut().take_pending().is_none(),
            "a chord pressed while a consent prompt is up must open no window at all: the \
             grab consumed it, and the human is answering a security question rather than \
             saying anything about the app their hand is on"
        );

        // ...and with no prompt up, the identical press reaches the hook. The
        // control half, so the assertion above cannot pass because the gate
        // never fires at all.
        let idle = Rc::new(RefCell::new(ConsentGrab::new()));
        let mut idle_stack = ConsentGate::new(
            idle,
            Rc::clone(&now),
            AttentionHook::new(Rc::clone(&signal), now, NoopHook),
        );
        assert_eq!(idle_stack.gate(&pressed[0]), Gate::Consume);
        assert!(
            signal.borrow_mut().take_pending().is_some(),
            "control: with no prompt up the same press must reach the attention hook"
        );
    }

    #[test]
    fn an_agent_cannot_answer_the_prompt_it_petitioned_for() {
        // THE trust property of this module, stated directly: an emulated
        // click aimed at a real button rectangle, with the human's own
        // pointer resting on that button (v0 shares one cursor), decides
        // nothing. Distinct from `agent_input_passes_the_grab_untouched`,
        // which asserts routing at coordinates that are scrim and would
        // pass even with the origin check deleted.
        for choice in [Choice::Allow(PersistenceRung::WhileRunning), Choice::Deny] {
            let (mut grab, _surface, _registry, _petition, t0) = armed();
            let now = awake(t0);
            let target = center_of(&grab, choice);

            // The human is looking at the button, cursor on it -- the most
            // favourable position an agent could borrow.
            grab.judge_parts(Origin::Physical, &motion(target.0, target.1), now);
            assert_eq!(
                grab.hit_test(),
                Some(choice),
                "fixture check: the pointer really is on {choice:?}"
            );

            // The agent clicks it.
            assert_eq!(
                grab.judge_parts(Origin::Emulated, &press(BTN_LEFT), now),
                Gate::Deliver
            );
            assert_eq!(
                grab.judge_parts(Origin::Emulated, &release(BTN_LEFT), now),
                Gate::Deliver
            );
            assert!(
                grab.take_decision().is_none(),
                "an agent must never be able to answer a consent prompt ({choice:?})"
            );

            // And the human's own click on the same pixel still works, so
            // this is a rejection of the *origin*, not of the geometry.
            click(&mut grab, target, now);
            assert_eq!(grab.take_decision().map(|d| d.choice), Some(choice));
        }
    }

    #[test]
    fn a_press_that_slides_off_its_button_decides_nothing() {
        // The recoverable-misclick affordance (module docs): press on
        // Allow, notice, slide onto Deny, release -- and nothing is
        // decided, because the release did not land on the button the
        // press armed. Neither choice fires: not the one armed, not the
        // one under the cursor.
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let now = awake(t0);
        let allow = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));
        let deny = center_of(&grab, Choice::Deny);

        grab.judge_parts(Origin::Physical, &motion(allow.0, allow.1), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &motion(deny.0, deny.1), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        assert!(grab.take_decision().is_none());

        // Sliding off the card entirely is the same story.
        grab.judge_parts(Origin::Physical, &motion(allow.0, allow.1), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &motion(1.0, 1.0), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        assert!(grab.take_decision().is_none());

        // ...and the prompt is still answerable afterwards.
        click(&mut grab, deny, now);
        assert_eq!(
            grab.take_decision().map(|d| d.choice),
            Some(Choice::Deny),
            "a cancelled click must not disable the prompt"
        );
    }

    #[test]
    fn a_release_only_commits_the_button_code_that_armed_it() {
        // Physical devices interleave codes; a right-button release must
        // not commit what the left button armed.
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let now = awake(t0);
        let deny = center_of(&grab, Choice::Deny);
        grab.judge_parts(Origin::Physical, &motion(deny.0, deny.1), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &release(BTN_RIGHT), now);
        assert!(grab.take_decision().is_none());
        // And the mismatched release disarmed, so BTN_LEFT's own release
        // (the human lifting the finger they pressed with) decides nothing
        // either -- fail-closed, never a decision from a confused pair.
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        assert!(grab.take_decision().is_none());
    }

    #[test]
    fn clicking_the_card_body_or_the_scrim_decides_nothing() {
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let now = awake(t0);
        // The scrim, far from the card.
        click(&mut grab, (2.0, 2.0), now);
        // The card's own title area: inside the card, outside every button.
        let (ox, oy) = {
            let prompt = grab.prompt.as_ref().unwrap();
            centered(prompt.card.0, prompt.card.1, VIEW.0, VIEW.1)
        };
        click(&mut grab, (f64::from(ox) + 20.0, f64::from(oy) + 20.0), now);
        assert!(grab.take_decision().is_none());
    }

    #[test]
    fn a_second_click_cannot_decide_the_same_petition_twice() {
        // The grab keeps consuming after a decision (the card is still on
        // screen until the embedder lowers it, and input must not start
        // reaching the app in that gap), but never queues a second
        // decision -- the exactly-once property, held on this side too.
        let (mut grab, mut surface, mut registry, petition, t0) = armed();
        let now = awake(t0);
        let deny = center_of(&grab, Choice::Deny);
        let allow = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));
        click(&mut grab, deny, now);
        click(&mut grab, allow, now);
        assert_eq!(
            grab.take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Deny
            })
        );
        assert!(grab.take_decision().is_none());
        assert_eq!(
            grab.judge_parts(Origin::Physical, &motion(5.0, 5.0), now),
            Gate::Consume,
            "input stays grabbed until the prompt is lowered"
        );

        grab.lower(&mut registry, &mut surface);
        assert_eq!(
            grab.judge_parts(Origin::Physical, &motion(5.0, 5.0), now),
            Gate::Deliver
        );
        assert!(grab.raised_petition().is_none());
        assert!(surface.prompt().is_none());
    }

    #[test]
    fn agent_input_passes_the_grab_untouched() {
        // The chokepoint owns agent actuation (`consent_held`); the router
        // must not grow a second authority check. Module docs carry the
        // full argument, including why silently dropping an admitted
        // actuation would be worse than letting it through. That an agent
        // cannot *decide* with those events is
        // `an_agent_cannot_answer_the_prompt_it_petitioned_for`; this is
        // only the routing half.
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let now = awake(t0);
        for kind in [
            motion(10.0, 10.0),
            press(BTN_LEFT),
            release(BTN_LEFT),
            SeatInputKind::Text {
                text: "agent text".into(),
            },
        ] {
            assert_eq!(
                grab.judge_parts(Origin::Emulated, &kind, now),
                Gate::Deliver
            );
        }
        assert!(grab.take_decision().is_none());
    }

    #[test]
    fn an_agent_cannot_move_the_hit_test_under_the_humans_click() {
        // v0 shares one cursor between origins, so an agent with a pointer
        // grant on a *different* petition can move it. That must not
        // relocate what the human's next click hits: the grab follows the
        // human's device only.
        let (mut grab, _surface, _registry, petition, t0) = armed();
        let now = awake(t0);
        let deny = center_of(&grab, Choice::Deny);
        let allow = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));

        grab.judge_parts(Origin::Physical, &motion(deny.0, deny.1), now);
        // The agent slides the shared cursor onto Allow...
        grab.judge_parts(Origin::Emulated, &motion(allow.0, allow.1), now);
        // ...and the human clicks where they were looking.
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        assert_eq!(
            grab.take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Deny
            }),
            "the human's pointer decides, never the agent's"
        );
    }

    #[test]
    fn a_petition_that_stopped_pending_cannot_be_raised() {
        // Timed out, withdrawn, or already resolved between queueing and
        // raising: nothing is shown and nothing is grabbed. A prompt for a
        // dead petition must not hold a human's input hostage.
        let (mut registry, petition) = pending_petition(WirePersistence::WhileRunning);
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        let mut grab = ConsentGrab::new();
        let t0 = t0();
        grab.set_view(VIEW);
        let expired =
            registry.expire_due(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        assert_eq!(expired.len(), 1);

        assert!(grab
            .raise(
                petition,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder
            )
            .is_none());
        assert!(grab.raised_petition().is_none());
        assert!(surface.prompt().is_none());
        assert_eq!(
            grab.judge_parts(Origin::Physical, &motion(1.0, 1.0), t0),
            Gate::Deliver
        );
    }

    #[test]
    fn a_raised_prompt_is_not_replaced_by_another_petitions() {
        // One prompt at a time. Replacing would leave the *first* petition
        // marked `prompt_shown` with nothing on screen for it, so
        // `consent_held` would keep refusing that principal until the
        // timeout for a prompt no human can see. A queue advances by
        // lowering first -- and lowering is what clears the flag.
        //
        // Both petitions carry the SAME identity, deliberately: with two
        // identities the `prompt_up_for` assertions below are vacuous, and
        // vacuous is how the missing `mark_prompt_hidden` survived review.
        let (mut registry, first) = pending_petition(WirePersistence::WhileRunning);
        let identity = PrincipalIdentity::parse(PROMPT_IDENTITY).unwrap();
        let realms = crate::realm::tests::registry_with(&["realm-0"]);
        let connection = registry.register_connection();
        let Admission::Pending { petition: second } = registry.admit(
            PetitionRequest {
                connection,
                identity: identity.clone(),
                realm_name: "realm-0".into(),
                grant_wire_id: 20,
                consent_wire_id: 21,
                resource: String::new(),
                seen: None,
                verbs: Verb::OBSERVE,
                expiry_ms: 0,
                max_event_rate: 0,
                persistence: WirePersistence::WhileRunning,
                flags: 0,
            },
            std::time::Instant::now(),
            &realms,
            false,
        ) else {
            panic!("an interactive petition must pend");
        };

        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        let mut grab = ConsentGrab::new();
        let t0 = t0();
        grab.set_view(VIEW);
        grab.raise(
            first,
            t0,
            &mut registry,
            &mut surface,
            &mut Scratch::new().recorder,
        )
        .expect("first");
        assert!(
            grab.raise(
                second,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder
            )
            .is_none(),
            "a second petition must not displace a raised prompt"
        );
        assert_eq!(grab.raised_petition(), Some(first));
        assert!(registry.prompt_up_for(&identity));

        // Re-raising the SAME petition is idempotent, not a refusal.
        assert!(grab
            .raise(
                first,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder
            )
            .is_some());

        // Lower, then raise: the queue advances -- and the lowered
        // petition stops holding `consent_held` the moment its card leaves
        // the screen, even though it is still pending.
        grab.lower(&mut registry, &mut surface);
        assert!(
            !registry.prompt_up_for(&identity),
            "a lowered prompt must not keep refusing its principal `consent_held`"
        );
        assert!(
            registry.prompt_content(first).is_some(),
            "lowering must not resolve the petition -- it goes back to queued"
        );
        assert!(grab
            .raise(
                second,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder
            )
            .is_some());
        assert_eq!(grab.raised_petition(), Some(second));
        assert!(registry.prompt_up_for(&identity), "the new prompt holds");
    }

    #[test]
    fn re_raising_the_same_petition_changes_nothing_at_all() {
        // "Ensure the front-of-queue prompt is up", called every loop
        // iteration, is the shape the doc blesses -- so it must be free
        // and inert. It was neither: it re-rasterized the card (bumping
        // the surface generation, which invalidates the nested backend's
        // whole window texture at frame cadence) and reset the `decided`
        // latch, so a human who clicked a second time on a card that had
        // not visibly changed queued a SECOND decision for one petition.
        let (mut grab, mut surface, mut registry, petition, t0) = armed();
        let now = awake(t0);
        let deny = center_of(&grab, Choice::Deny);
        let allow = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));
        let generation = surface.generation();

        click(&mut grab, deny, now);

        // The embedder's idempotent "keep it up" call, a hundred times.
        for _ in 0..100 {
            assert!(grab
                .raise(
                    petition,
                    now,
                    &mut registry,
                    &mut surface,
                    &mut Scratch::new().recorder
                )
                .is_some());
        }
        assert_eq!(
            surface.generation(),
            generation,
            "a no-op raise must not invalidate the card raster"
        );

        // The human, seeing nothing happen, clicks the other button.
        click(&mut grab, allow, now);
        assert_eq!(
            grab.take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Deny
            })
        );
        assert!(
            grab.take_decision().is_none(),
            "exactly one decision per petition, across any number of raises"
        );
    }

    #[test]
    fn a_grab_never_outlives_its_petitions_deadline() {
        // The backstop against a permanent human input lockout (module
        // docs). A petition can die while its prompt is up -- the consent
        // timeout is the ordinary case -- and every path that removes it
        // lives outside this module. Past the deadline the grab lets go on
        // its own, without being told and without a registry borrow.
        let (mut grab, mut surface, mut registry, petition, _t0) = armed();
        let deadline = registry
            .pending_deadline(petition)
            .expect("the petition is pending");

        // Just inside: still grabbed, still answerable.
        assert_eq!(
            grab.judge_parts(
                Origin::Physical,
                &motion(5.0, 5.0),
                deadline - Duration::from_millis(1)
            ),
            Gate::Consume
        );

        // At the deadline (half-open, matching the registry's own rule)
        // the human has their machine back, whatever the embedder did.
        for kind in [
            motion(5.0, 5.0),
            press(BTN_LEFT),
            release(BTN_LEFT),
            key(0xff1b, KeyState::Pressed),
        ] {
            assert_eq!(
                grab.judge_parts(Origin::Physical, &kind, deadline),
                Gate::Deliver,
                "{kind:?} must reach the app once the prompt's petition is due"
            );
        }
        // And no click on the dead card can decide anything.
        let allow = center_of(&grab, Choice::Allow(PersistenceRung::WhileRunning));
        click(&mut grab, allow, deadline);
        assert!(grab.take_decision().is_none());

        // The registry state is still the grab's to settle -- the deadline
        // releases input, `retire_stale` takes the pixels down and clears
        // the flag once the petition actually leaves the table.
        registry.expire_due(deadline);
        assert!(grab.retire_stale(&mut registry, &mut surface));
        assert!(surface.prompt().is_none());
        assert!(grab.raised_petition().is_none());
        assert!(
            !grab.retire_stale(&mut registry, &mut surface),
            "idempotent"
        );
    }

    #[test]
    fn raising_over_a_dead_prompt_heals_instead_of_wedging() {
        // `raise` returning `None` while leaving a dead petition's card up
        // and the human's input grabbed is indistinguishable, to the
        // caller, from "someone else's prompt is up, retry later" -- the
        // reading that turns one missed `lower` into a permanent lockout.
        let (mut grab, mut surface, mut registry, first, t0) = armed();
        let realms = crate::realm::tests::registry_with(&["realm-0"]);
        let connection = registry.register_connection();
        let Admission::Pending { petition: second } = registry.admit(
            PetitionRequest {
                connection,
                identity: PrincipalIdentity::parse(PROMPT_IDENTITY).unwrap(),
                realm_name: "realm-0".into(),
                grant_wire_id: 20,
                consent_wire_id: 21,
                resource: String::new(),
                seen: None,
                verbs: Verb::OBSERVE,
                expiry_ms: 0,
                max_event_rate: 0,
                persistence: WirePersistence::WhileRunning,
                flags: 0,
            },
            std::time::Instant::now(),
            &realms,
            false,
        ) else {
            panic!("an interactive petition must pend");
        };

        // The armed petition times out and the embedder has not lowered.
        registry.expire_due(std::time::Instant::now() + Duration::from_secs(3600));
        assert_eq!(grab.raised_petition(), Some(first));

        // Raising the next one heals rather than refusing: the dead card
        // comes down, the grab is released, and the queue advances.
        assert!(grab
            .raise(
                second,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder
            )
            .is_none());
        assert!(grab.raised_petition().is_none(), "the dead prompt is gone");
        assert!(surface.prompt().is_none());
    }

    #[test]
    fn lowering_discards_a_decision_nobody_drained() {
        // `lower` clears the in-flight press; a committed-but-undrained
        // decision is the same thing one step later, and leaving it queued
        // meant a click on a card since taken off screen could resolve a
        // still-pending petition at an arbitrary later time. Losing it
        // costs a timeout, which is refusal.
        let (mut grab, mut surface, mut registry, petition, t0) = armed();
        let deny = center_of(&grab, Choice::Deny);
        click(&mut grab, deny, awake(t0));

        grab.lower(&mut registry, &mut surface);
        assert!(
            grab.take_decision().is_none(),
            "a decision must not outlive the card it was taken on"
        );
        assert!(
            registry.prompt_content(petition).is_some(),
            "and the petition is untouched: still pending, still answerable"
        );
    }

    #[test]
    fn raising_marks_the_prompt_shown_so_consent_held_becomes_true() {
        // The one-moment property: the pixels, the grab, the chokepoint's
        // `consent_held` state and the flight-recorder entry all begin
        // together, because one call does all four.
        use crate::recorder::tests::{cleanup, of_kind, read_log};

        let (mut registry, petition) = pending_petition(WirePersistence::WhileRunning);
        let identity = PrincipalIdentity::parse(PROMPT_IDENTITY).unwrap();
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        let mut grab = ConsentGrab::new();
        let (mut recorder, log_path) = scratch_recorder("consent-grab-shown");
        grab.set_view(VIEW);
        assert!(
            !registry.prompt_up_for(&identity),
            "queued is not shown (petitions.rs: the consent_held mapping)"
        );

        let route = grab
            .raise(petition, t0(), &mut registry, &mut surface, &mut recorder)
            .expect("pending");
        assert_eq!(route.consent_wire_id, 11);
        assert!(registry.prompt_up_for(&identity));
        assert!(surface.prompt().is_some());
        assert_eq!(grab.raised_petition(), Some(petition));

        // The log states that a human was asked, written where the state
        // changed rather than by the separate wire call that can refuse.
        recorder.finish();
        let log = read_log(&log_path);
        let shown: Vec<_> = of_kind(&log, "consent_transition")
            .into_iter()
            .filter(|e| e.str("state") == "shown")
            .collect();
        assert_eq!(shown.len(), 1, "exactly one `shown` entry");
        assert_eq!(shown[0].str("petition"), petition.to_string());
        cleanup(&log_path);
    }

    #[test]
    fn the_hit_test_follows_the_card_when_the_view_changes() {
        // The card is centered, so a different view puts the buttons
        // somewhere else. Hit-testing derives the origin from the current
        // view through the compositor's own `centered`, so the two cannot
        // disagree -- the property that keeps a click landing on the button
        // the human sees.
        let (mut grab, _surface, _registry, petition, t0) = armed();
        let now = awake(t0);
        let deny_at_900x700 = center_of(&grab, Choice::Deny);

        const BIGGER: (u32, u32) = (1400, 1000);
        grab.set_view(BIGGER);
        // The old coordinates now point at the scrim.
        click(&mut grab, deny_at_900x700, now);
        assert!(grab.take_decision().is_none());

        // The button's new position decides.
        let prompt_card = {
            let prompt = grab.prompt.as_ref().unwrap();
            (
                prompt.card,
                grab.buttons()
                    .expect("the prompt is still answerable")
                    .to_vec(),
            )
        };
        let (ox, oy) = centered(prompt_card.0 .0, prompt_card.0 .1, BIGGER.0, BIGGER.1);
        let deny = prompt_card
            .1
            .iter()
            .find(|b| b.choice == Choice::Deny)
            .expect("Deny is always offered");
        click(
            &mut grab,
            (
                f64::from(ox + deny.rect.x) + f64::from(deny.rect.w) / 2.0,
                f64::from(oy + deny.rect.y) + f64::from(deny.rect.h) / 2.0,
            ),
            now,
        );
        assert_eq!(
            grab.take_decision(),
            Some(Decision {
                petition,
                choice: Choice::Deny
            })
        );
    }

    #[test]
    fn a_once_petition_offers_no_button_the_registry_would_refuse() {
        // The prompt only draws rungs that narrow, so the grab can only
        // ever produce a decision `resolve_human` accepts. Checked through
        // the geometry rather than the choice list, because the grab's
        // output is what the state machine sees.
        let (mut registry, petition) = pending_petition(WirePersistence::Once);
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        let mut grab = ConsentGrab::new();
        grab.set_view(VIEW);
        grab.raise(
            petition,
            t0(),
            &mut registry,
            &mut surface,
            &mut Scratch::new().recorder,
        )
        .expect("pending");
        let offered: Vec<Choice> = grab
            .buttons()
            .expect("the prompt is still answerable")
            .iter()
            .map(|b| b.choice)
            .collect();
        assert_eq!(
            offered,
            vec![Choice::Allow(PersistenceRung::Once), Choice::Deny],
            "a `once` petition must not be offered a longer rung"
        );
    }

    #[test]
    fn non_finite_pointer_coordinates_never_hit_a_button() {
        // `f64 as i32` maps NaN to 0, which would land at the card's
        // top-left corner. A consent decision must not come out of
        // arithmetic nobody meant (see `card_local`).
        assert_eq!(card_local(f64::NAN, 0), None);
        assert_eq!(card_local(f64::INFINITY, 0), None);
        assert_eq!(card_local(f64::NEG_INFINITY, 0), None);
        assert_eq!(card_local(10.75, 4), Some(6));
        assert_eq!(card_local(-0.5, 0), Some(-1), "floor, not truncate");

        let (mut grab, _surface, _registry, _petition, t0) = armed();
        click(&mut grab, (f64::NAN, f64::NAN), awake(t0));
        assert!(grab.take_decision().is_none());
    }

    #[test]
    fn the_gate_delegates_events_the_grab_does_not_take() {
        // The wrapper's own contract: `observe` is unconditional
        // pass-through, and an event the grab declines to consume is
        // handed to the inner gate rather than swallowed. The
        // *short-circuit* half -- a consumed physical event never reaching
        // the inner gate, while the tap still sees it -- is proved through
        // the real router in `crate::input`'s tests, where a
        // physical-origin event can be minted (intake keeps that
        // constructor private, by design).
        use std::cell::Cell;

        struct Spy {
            observed: Rc<Cell<usize>>,
            gated: Rc<Cell<usize>>,
        }
        impl PreemptionHook for Spy {
            fn observe(&mut self, _input: &SeatInput) {
                self.observed.set(self.observed.get() + 1);
            }

            // A terminal test double owns no attention signal. Spelled out because
            // `PreemptionHook::attention` deliberately has no default: a wrapping
            // hook that inherited `None` would silently disable the human's
            // attention key, which is the shape of the bug #212's review found in
            // `PresenceHook`.
            fn attention(
                &self,
            ) -> Option<std::rc::Rc<std::cell::RefCell<crate::attention::AttentionSignal>>>
            {
                None
            }
            fn clipboard(
                &self,
            ) -> Option<std::rc::Rc<std::cell::RefCell<crate::clipboard::ClipboardSignal>>>
            {
                None
            }
            fn screenshot(
                &self,
            ) -> Option<std::rc::Rc<std::cell::RefCell<crate::screenshot::ScreenshotSignal>>>
            {
                None
            }

            fn grants_panel(
                &self,
            ) -> Option<std::rc::Rc<std::cell::RefCell<crate::grants_panel::chord::GrantsSignal>>>
            {
                None
            }
            fn backlight(
                &self,
            ) -> Option<std::rc::Rc<std::cell::RefCell<crate::backlight::BacklightSignal>>>
            {
                None
            }
            fn gate(&mut self, _input: &SeatInput) -> Gate {
                self.gated.set(self.gated.get() + 1);
                Gate::Deliver
            }
        }

        let (grab, _surface, _registry, _petition, t0) = armed();
        let grab = Rc::new(RefCell::new(grab));
        let observed = Rc::new(Cell::new(0));
        let gated = Rc::new(Cell::new(0));
        let mut gate = ConsentGate::new(
            Rc::clone(&grab),
            Rc::new(Cell::new(awake(t0))),
            Spy {
                observed: Rc::clone(&observed),
                gated: Rc::clone(&gated),
            },
        );

        let input = SeatInput::emulated(motion(1.0, 1.0));
        gate.observe(&input);
        assert_eq!(gate.gate(&input), Gate::Deliver);
        assert_eq!((observed.get(), gated.get()), (1, 1));
    }

    /// **A raised consent prompt does not swallow the VT escape** (WS-E.3.5,
    /// D-031(2)).
    ///
    /// A consent grab seizes the *whole* input stream — that is its point —
    /// so a human who cannot answer a card, or does not want to, must still be
    /// able to leave the terminal. `crate::vt::VtHook` therefore sits outside
    /// this gate as well as outside the lock, and the resulting state is
    /// already handled: `resume_physical_seat` restarts the guard and clears
    /// `armed` on return (D-030(5)), so the card the human comes back to is
    /// not one press from committing.
    ///
    /// It lives here rather than in `crate::vt` because arming a real grab
    /// needs a real `PetitionRegistry` and `Recorder`, and those fixtures are
    /// this module's. The control comes first, so the positive cannot pass
    /// against a grab that is consuming nothing.
    #[cfg(feature = "drm-backend")]
    #[test]
    fn a_raised_consent_prompt_does_not_swallow_the_vt_escape() {
        use crate::input::{KeySource, NoopHook, SeatInputKind};
        use vitrin_protocol::generated::vitrin_shim_seat::KeyState;

        fn key(keysym: u32, state: KeyState) -> SeatInput {
            crate::input::tests::physical_for_test(SeatInputKind::Key {
                source: KeySource::Keysym,
                keysym,
                state,
            })
        }

        let (grab, _surface, _registry, _petition, t0) = armed();
        let now = Rc::new(Cell::new(awake(t0)));
        let signal = Rc::new(RefCell::new(
            crate::vt::VtSignal::new().expect("twelve bindings"),
        ));
        let mut hook = crate::vt::VtHook::new(
            Rc::clone(&signal),
            ConsentGate::new(Rc::new(RefCell::new(grab)), Rc::clone(&now), NoopHook),
        );
        let feed = |hook: &mut crate::vt::VtHook<ConsentGate<NoopHook>>, input: &SeatInput| {
            hook.observe(input);
            hook.gate(input)
        };

        // The control: with a card up, an ordinary key reaches no app.
        assert_eq!(
            feed(&mut hook, &key(0x61, KeyState::Pressed)),
            Gate::Consume,
            "a raised prompt must be consuming input, or the assertion below is vacuous"
        );

        // ...and the way out still works. `ctrl+alt+f2` -> VT 2.
        feed(&mut hook, &key(0xffe3, KeyState::Pressed));
        feed(&mut hook, &key(0xffe9, KeyState::Pressed));
        assert_eq!(
            feed(&mut hook, &key(0xffbf, KeyState::Pressed)),
            Gate::Consume
        );
        assert_eq!(
            signal
                .borrow_mut()
                .take_pending()
                .expect("a human who cannot answer a card must still be able to leave")
                .target()
                .get(),
            2
        );
    }

    // -- the interactive panel (P2.6.6's prerequisite) ----------------------
    //
    // Every test below drives a card no deployment can raise: nothing in the
    // shipped tree constructs a `PanelContent` (see
    // `PetitionRegistry::prompt_content`), so these prove the mechanism and
    // are not evidence that anything reaches it. `give_panel_for_test` is the
    // seam, and it is `#[cfg(test)]` so it cannot become that reach.

    /// A panel with eight filled slots out of forty, nothing hovered.
    ///
    /// The names are ordinary ASCII, because these tests are about the grab's
    /// geometry and arming rules rather than about transcription -- what the
    /// rows *say* is `consent::render`'s subject and is tested there.
    fn panel() -> PanelContent {
        panel_of(super::super::render::PANEL_ROWS)
    }

    /// A panel with `filled` rows out of forty.
    fn panel_of(filled: u16) -> PanelContent {
        use crate::consent::PanelRow;

        PanelContent {
            rows: (0..filled)
                .map(|i| PanelRow {
                    name: crate::paint::transcript::encode(format!("row-{i}.txt").as_bytes()),
                    tag: None,
                })
                .collect(),
            highlight: None,
            offset: 0,
            total: 40,
            query: crate::paint::transcript::encode(b""),
        }
    }

    /// Raise an ordinary prompt and then give it a panel.
    fn panelled() -> (
        ConsentGrab,
        ConsentSurface,
        PetitionRegistry,
        PetitionId,
        Instant,
    ) {
        let (mut grab, mut surface, registry, petition, t0) = armed();
        grab.give_panel_for_test(&mut surface, panel());
        (grab, surface, registry, petition, t0)
    }

    /// The centre of panel slot `index`, in view coordinates.
    fn slot_center(grab: &ConsentGrab, index: u16) -> (f64, f64) {
        let prompt = grab.prompt.as_ref().expect("a prompt is up");
        let Answerable::Open(ref open) = prompt.answerable else {
            panic!("the prompt is still answerable");
        };
        let slot = open
            .panel
            .as_ref()
            .expect("the card drew a panel")
            .slots
            .iter()
            .find(|s| s.index == index)
            .expect("the panel drew this slot");
        let (ox, oy) = centered(prompt.card.0, prompt.card.1, VIEW.0, VIEW.1);
        (
            f64::from(ox + slot.rect.x) + f64::from(slot.rect.w) / 2.0,
            f64::from(oy + slot.rect.y) + f64::from(slot.rect.h) / 2.0,
        )
    }

    fn scroll(value120: i32) -> SeatInputKind {
        SeatInputKind::Scroll {
            axis: Axis::Vertical,
            value120,
        }
    }

    /// Past the guard interval, where a press may arm something.
    fn past_guard(t0: Instant) -> Instant {
        t0 + GUARD_INTERVAL + Duration::from_millis(1)
    }

    /// **A card is navigable because a panel was painted, never because a
    /// flag said so.**
    ///
    /// The two halves of the claim in one test: the prompt every petition in
    /// this tree can actually raise draws no panel and navigates nothing, and
    /// the same prompt given one navigates. If a future change makes
    /// `Card::panel` and the grab's idea of interactivity separate values,
    /// this is where they diverge.
    #[test]
    fn only_a_card_that_drew_a_panel_navigates() {
        let (mut grab, _surface, _registry, _petition, t0) = armed();
        assert!(
            grab.prompt
                .as_ref()
                .and_then(|p| match p.answerable {
                    Answerable::Open(ref open) => open.panel.as_ref(),
                    Answerable::Answered => None,
                })
                .is_none(),
            "an ordinary petition's card must draw no panel: nothing in this tree builds a \
             PanelContent, so a card that had one would mean the production path grew a way to"
        );
        grab.judge_parts(Origin::Physical, &motion(100.0, 100.0), t0);
        grab.judge_parts(Origin::Physical, &scroll(SCROLL_DETENT), t0);
        assert!(
            grab.take_navigation().is_none(),
            "a card with no panel must produce no navigation from any event"
        );

        let (mut grab, _surface, _registry, petition, t0) = panelled();
        let (x, y) = slot_center(&grab, 3);
        grab.judge_parts(Origin::Physical, &motion(x, y), t0);
        assert_eq!(
            grab.take_navigation(),
            Some(Navigation {
                subject: Subject::Petition(petition),
                step: Step::Hover(Some(3))
            }),
            "the same prompt, given a painted panel, reports the slot under the pointer"
        );
    }

    /// **An agent's pointer navigates nothing**, exactly as it answers
    /// nothing.
    ///
    /// The `origin != Physical` early return is the whole "an agent cannot
    /// answer its own prompt" property, and navigation had to go below it
    /// rather than beside it. An agent that could scroll a human's picker
    /// could put a different entry under the human's finger — the same hazard
    /// as sliding a button, one layer in.
    #[test]
    fn an_emulated_pointer_cannot_navigate_a_panel() {
        let (mut grab, _surface, _registry, _petition, t0) = panelled();
        let (x, y) = slot_center(&grab, 2);
        for kind in [
            motion(x, y),
            scroll(SCROLL_DETENT),
            press(BTN_LEFT),
            release(BTN_LEFT),
        ] {
            grab.judge_parts(Origin::Emulated, &kind, past_guard(t0));
        }
        assert!(
            grab.take_navigation().is_none(),
            "an emulated event navigated a human's panel"
        );
    }

    /// Press and release on one slot activates it; sliding off does not.
    #[test]
    fn a_slot_activates_on_press_and_release_and_cancels_on_slide_off() {
        let (mut grab, _surface, _registry, petition, t0) = panelled();
        let now = past_guard(t0);
        let (x, y) = slot_center(&grab, 4);
        grab.judge_parts(Origin::Physical, &motion(x, y), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        let steps: Vec<Step> = std::iter::from_fn(|| grab.take_navigation())
            .map(|n| {
                assert_eq!(n.subject, Subject::Petition(petition));
                n.step
            })
            .collect();
        assert!(
            steps.contains(&Step::Activate(4)),
            "press and release on one slot must activate it; got {steps:?}"
        );

        // Slide off between press and release: the same affordance the choice
        // row has, and it must cancel.
        let (mut grab, _surface, _registry, _petition, t0) = panelled();
        let now = past_guard(t0);
        let (x, y) = slot_center(&grab, 4);
        let (ox, oy) = slot_center(&grab, 6);
        grab.judge_parts(Origin::Physical, &motion(x, y), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &motion(ox, oy), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        let steps: Vec<Step> = std::iter::from_fn(|| grab.take_navigation())
            .map(|n| n.step)
            .collect();
        assert!(
            !steps.iter().any(|s| matches!(s, Step::Activate(_))),
            "a press that slid off its slot must activate nothing; got {steps:?}"
        );
    }

    /// **A press armed before a seat pause must not commit after it**
    /// (issue #346).
    ///
    /// `restart_guard` runs on every not-visible -> visible transition: a
    /// lock lowering over a live prompt, and the seat handing the devices
    /// back after a VT switch. It cleared the choice row's `armed` and left
    /// the panel's `pressed` behind, so a finger that went down before the
    /// switch committed on the first release after the human returned.
    ///
    /// The epoch stamp is deliberately asserted to be *unchanged* across the
    /// pause. That is what makes this test non-vacuous: `Panel::epoch`'s only
    /// writer is the panel-refresh path, so if a future change made a pause
    /// refresh content, the epoch guard would start catching this on its own
    /// and the test would keep passing while `restart_guard` silently
    /// regressed. Pinning the epoch means this test can only be satisfied by
    /// the disarm it is actually about.
    #[test]
    fn a_slot_press_does_not_survive_a_seat_pause() {
        let (mut grab, _surface, _registry, _petition, t0) = panelled();
        let now = past_guard(t0);
        let (x, y) = slot_center(&grab, 4);
        grab.judge_parts(Origin::Physical, &motion(x, y), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);

        let epoch_before = grab
            .open()
            .and_then(|o| o.panel.as_ref())
            .expect("the card drew a panel")
            .epoch;

        // The seat goes away and comes back: a VT switch, or a lock lowering
        // over the live prompt. Only the guard restarts.
        assert!(
            grab.restart_guard(now),
            "a prompt is up, so the guard restarts"
        );

        let epoch_after = grab
            .open()
            .and_then(|o| o.panel.as_ref())
            .expect("the panel survives the pause")
            .epoch;
        assert_eq!(
            epoch_before, epoch_after,
            "a seat pause refreshes no content, so the epoch guard is not what \
             defends this; if this ever fails, this test has stopped checking \
             what it was written for"
        );

        // The human comes back and lifts the finger, on the same slot.
        let after = past_guard(now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), after);

        let steps: Vec<Step> = std::iter::from_fn(|| grab.take_navigation())
            .map(|n| n.step)
            .collect();
        assert!(
            !steps.iter().any(|s| matches!(s, Step::Activate(_))),
            "a press armed before the pause must activate nothing after it; got {steps:?}"
        );
    }

    /// **The panel is inside the guard interval too.**
    ///
    /// A navigable card is still a card that just appeared, so a press
    /// arriving before the human could have read it must arm nothing on the
    /// panel either — not just nothing on the choice row.
    #[test]
    fn a_press_inside_the_guard_interval_arms_no_slot() {
        let (mut grab, _surface, _registry, _petition, t0) = panelled();
        let (x, y) = slot_center(&grab, 1);
        grab.judge_parts(Origin::Physical, &motion(x, y), t0);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), t0);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), t0);
        let steps: Vec<Step> = std::iter::from_fn(|| grab.take_navigation())
            .map(|n| n.step)
            .collect();
        assert!(
            !steps.iter().any(|s| matches!(s, Step::Activate(_))),
            "a press inside the guard interval activated a slot; got {steps:?}"
        );
    }

    /// **Content that changed under a resting finger activates nothing.**
    ///
    /// The panel's half of the guard argument. Stepping into a directory
    /// relabels every row while the human's finger is still down on one; a
    /// press armed against the old listing must not commit against the new.
    #[test]
    fn a_refresh_between_press_and_release_discards_the_press() {
        let (mut grab, mut surface, _registry, _petition, t0) = panelled();
        let now = past_guard(t0);
        let (x, y) = slot_center(&grab, 2);
        grab.judge_parts(Origin::Physical, &motion(x, y), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        assert_eq!(
            grab.refresh_panel(
                PanelContent {
                    highlight: Some(2),
                    ..panel()
                },
                &mut surface
            ),
            Applied::Redrawn,
            "a changed panel must repaint"
        );
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        let steps: Vec<Step> = std::iter::from_fn(|| grab.take_navigation())
            .map(|n| n.step)
            .collect();
        assert!(
            !steps.iter().any(|s| matches!(s, Step::Activate(_))),
            "a press survived a content change under the finger; got {steps:?}"
        );
    }

    /// **A refresh never resizes the card**, which is what keeps the Deny
    /// button still while a list scrolls under it.
    ///
    /// The panel's height is a constant, so every content the panel can hold
    /// produces the same card. `Applied::Reshaped` is unreachable, and this
    /// is where that is checked rather than asserted in a comment.
    #[test]
    fn no_panel_content_can_resize_the_card() {
        let (mut grab, mut surface, _registry, _petition, _t0) = panelled();
        let size = grab.prompt.as_ref().expect("a prompt is up").card;
        for (filled, highlight, offset, total) in [
            (0u16, None, 0u32, 0u32),
            (1, Some(0), 0, 1),
            (super::super::render::PANEL_ROWS, Some(7), 32, 40),
            (super::super::render::PANEL_ROWS, None, 999, 100_000),
        ] {
            let applied = grab.refresh_panel(
                PanelContent {
                    highlight,
                    offset,
                    total,
                    ..panel_of(filled)
                },
                &mut surface,
            );
            assert_ne!(
                applied,
                Applied::Reshaped,
                "panel content {filled}/{total} resized the card"
            );
            assert_eq!(
                grab.prompt.as_ref().expect("a prompt is up").card,
                size,
                "the card's size moved with its panel content"
            );
        }
    }

    /// An unchanged panel is not repainted, so a pointer resting inside one
    /// slot does not re-rasterize the card on every motion event.
    #[test]
    fn an_unchanged_panel_does_not_repaint() {
        let (mut grab, mut surface, _registry, _petition, _t0) = panelled();
        let generation = surface.generation();
        assert_eq!(
            grab.refresh_panel(panel(), &mut surface),
            Applied::Unchanged,
            "refreshing with the content already on screen must do nothing"
        );
        assert_eq!(
            surface.generation(),
            generation,
            "an unchanged panel bumped the generation, which re-uploads the whole window texture"
        );
    }

    /// Scroll is emitted per detent, not per event.
    #[test]
    fn scroll_accumulates_to_whole_detents() {
        let (mut grab, _surface, _registry, petition, t0) = panelled();
        // Three sub-detent events that together make one detent.
        for _ in 0..3 {
            grab.judge_parts(Origin::Physical, &scroll(SCROLL_DETENT / 3), t0);
        }
        assert_eq!(
            grab.take_navigation(),
            Some(Navigation {
                subject: Subject::Petition(petition),
                step: Step::Scroll(1)
            }),
            "three thirds of a detent must produce exactly one step"
        );
        assert!(grab.take_navigation().is_none(), "and nothing more");
    }

    /// **An answered prompt navigates nothing and decides nothing.**
    ///
    /// Both halves come from the same fact rather than from two checks:
    /// answering replaces `Answerable::Open` — which held the choice
    /// rectangles *and* the panel — with `Answered`, which holds neither. A
    /// second decision has no button to hit and a navigation has no slot.
    #[test]
    fn an_answered_prompt_has_neither_buttons_nor_a_panel() {
        let (mut grab, _surface, _registry, _petition, t0) = panelled();
        let now = past_guard(t0);
        let deny = center_of(&grab, Choice::Deny);
        click(&mut grab, deny, now);
        assert!(
            grab.take_decision().is_some(),
            "the click must have decided"
        );
        assert!(
            grab.buttons().is_none(),
            "an answered prompt still holds choice rectangles a second click could hit"
        );
        // Drain the navigations the click itself produced, then try to make
        // more against the answered card.
        while grab.take_navigation().is_some() {}
        let (x, y) = slot_center_after_answer(&grab);
        grab.judge_parts(Origin::Physical, &motion(x, y), now);
        grab.judge_parts(Origin::Physical, &scroll(SCROLL_DETENT), now);
        grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
        grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        assert!(
            grab.take_navigation().is_none(),
            "an answered prompt produced a navigation"
        );
        assert!(
            grab.take_decision().is_none(),
            "an answered prompt produced a second decision"
        );
    }

    /// Somewhere inside the card of an answered prompt. The slots are gone,
    /// so this cannot ask the panel where they were — it uses the card's
    /// centre, which was inside the panel's column when it was drawn.
    fn slot_center_after_answer(grab: &ConsentGrab) -> (f64, f64) {
        let prompt = grab.prompt.as_ref().expect("a prompt is up");
        let (ox, oy) = centered(prompt.card.0, prompt.card.1, VIEW.0, VIEW.1);
        (
            f64::from(ox) + f64::from(prompt.card.0) / 2.0,
            f64::from(oy) + f64::from(prompt.card.1) / 2.0,
        )
    }

    // -- the second subject: a raised picker (issue #190) ------------------

    const XK_DOWN: u32 = 0xff52 + 2;
    const XK_RETURN: u32 = 0xff0d;
    const XK_ESCAPE: u32 = 0xff1b;

    fn designation(raw: u32) -> DesignationId {
        DesignationId::from_u32_for_test(raw)
    }

    /// A grab holding a picker, with the ticket's own deadline.
    fn picking(deadline_in: Duration) -> (ConsentGrab, DesignationId, Instant) {
        let mut grab = ConsentGrab::new();
        let t0 = t0();
        grab.set_view(VIEW);
        let id = designation(1);
        assert!(grab.raise_picker(id, t0 + deadline_in, t0));
        (grab, id, t0)
    }

    /// **The distinction the three accessors exist for.**
    #[test]
    fn a_raised_picker_is_raised_but_is_not_a_raised_petition() {
        let (grab, id, _t0) = picking(Duration::from_secs(90));
        assert_eq!(grab.raised(), Some(Subject::Designation(id)));
        assert_eq!(
            grab.raised_petition(),
            None,
            "a picker is not a petition, and the petition queue must not advance past it"
        );
        assert_eq!(grab.raised_designation(), Some(id));
    }

    /// **A petition card is never raised over a live picker.**
    ///
    /// The failure this prevents is not hypothetical: with the accessor these
    /// replaced, `service_consent_round`'s "is a prompt up" guard read `None`
    /// while a picker held the human's keyboard.
    #[test]
    fn a_petition_cannot_be_raised_over_a_picker() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let (mut registry, petition) = pending_petition(WirePersistence::WhileRunning);
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        assert!(
            grab.raise(
                petition,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder,
            )
            .is_none(),
            "raising a consent card over a picker would put two security questions in front \
             of one human with one keyboard"
        );
        assert_eq!(grab.raised_designation(), Some(designation(1)));
    }

    /// GHSA-grcc: the same click point, on two successive cards of one petitioner.
    #[test]
    fn hum_the_place_that_said_deny_never_says_allow() {
        let run = |persistence, at: Option<(f64, f64)>| {
            let (mut registry, petition) = pending_petition(persistence);
            let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
            let mut grab = ConsentGrab::new();
            let t = t0();
            grab.set_view(VIEW);
            grab.raise(
                petition,
                t,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder,
            )
            .unwrap();
            let card = grab.prompt.as_ref().unwrap().card;
            let (ox, oy) = centered(card.0, card.1, VIEW.0, VIEW.1);
            let deny = grab
                .buttons()
                .unwrap()
                .iter()
                .find(|b| b.choice == Choice::Deny)
                .unwrap()
                .rect;
            let p = at.unwrap_or((f64::from(ox + deny.x + 20), f64::from(oy + deny.y + 10)));
            click(&mut grab, p, awake(t));
            (p, grab.take_decision().map(|d| d.choice))
        };
        let (p, first) = run(WirePersistence::Once, None);
        assert_eq!(
            first,
            Some(Choice::Deny),
            "control: the human denies card A at {p:?}"
        );
        let (_, second) = run(WirePersistence::WhileRunning, Some(p));
        assert!(
            !matches!(second, Some(Choice::Allow(_))),
            "the same click on card B (same verbs, longer rung) answered {second:?}"
        );
    }

    /// Keys drive a picker, and every one of them is still consumed.
    #[test]
    fn keys_drive_a_raised_picker() {
        let (mut grab, id, t0) = picking(Duration::from_secs(90));
        let now = awake(t0);
        assert_eq!(
            grab.judge_parts(Origin::Physical, &key(XK_DOWN, KeyState::Pressed), now),
            Gate::Consume,
            "a picker holds the keyboard exactly as a card does"
        );
        assert_eq!(
            grab.take_step(),
            Some((id, PickerStep::Move(crate::picker::keys::Motion::Down))),
            "the step must name the designation it was typed against"
        );
        grab.judge_parts(Origin::Physical, &key(XK_RETURN, KeyState::Pressed), now);
        assert_eq!(grab.take_step(), Some((id, PickerStep::Confirm)));
        assert!(grab.take_step().is_none());
    }

    /// **Escape asks the picker for nothing**, and is still consumed — the
    /// dead-man chord's key is not a dialog dismissal.
    #[test]
    fn escape_queues_no_picker_step() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let now = awake(t0);
        assert_eq!(
            grab.judge_parts(Origin::Physical, &key(XK_ESCAPE, KeyState::Pressed), now),
            Gate::Consume
        );
        assert!(
            grab.take_step().is_none(),
            "Escape belongs to the dead-man chord; a picker that decoded it would turn the \
             key a human reaches for to stop something into a dialog dismissal"
        );
    }

    /// **The guard interval covers a picker's confirm exactly as it covers a
    /// panel press.** A Return already travelling toward the screen when the
    /// picker appeared must not mint a descriptor.
    #[test]
    fn a_key_inside_the_guard_interval_drives_nothing() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let inside = t0 + GUARD_INTERVAL - Duration::from_millis(1);
        assert_eq!(
            grab.judge_parts(Origin::Physical, &key(XK_RETURN, KeyState::Pressed), inside),
            Gate::Consume,
            "still consumed: it must not reach the app either"
        );
        assert!(
            grab.take_step().is_none(),
            "a confirm inside the guard interval mints a descriptor the human never asked for"
        );
        grab.judge_parts(
            Origin::Physical,
            &key(XK_RETURN, KeyState::Pressed),
            inside + GUARD_INTERVAL,
        );
        assert!(
            grab.take_step().is_some(),
            "and past the guard the same key works, or this test proves only that the key is \
             inert"
        );
    }

    /// **A human who is typing when the picker appears tells it nothing**
    /// (GHSA-q2hq-g3ff-m3ff).
    ///
    /// The agent picks the moment, so it picks the middle of a sentence. The
    /// guard therefore waits for the keyboard to go quiet: 500 ms from the
    /// raise *and* from the last key pressed.
    #[test]
    fn a_line_being_typed_when_the_picker_appears_drives_nothing() {
        let (mut grab, id, t0) = picking(Duration::from_secs(90));
        let mut now = t0;
        // Eight keys a second for four seconds, then Return.
        for i in 0..32u32 {
            now += Duration::from_millis(125);
            let letter = key(0x61 + i % 26, KeyState::Pressed);
            assert_eq!(
                grab.judge_parts(Origin::Physical, &letter, now),
                Gate::Consume
            );
        }
        now += Duration::from_millis(125);
        grab.judge_parts(Origin::Physical, &key(XK_RETURN, KeyState::Pressed), now);
        assert!(
            grab.take_step().is_none(),
            "a line typed at the app became the picker's filter, and its Return a confirm"
        );

        // After the pause the picker listens, and then at any speed.
        now += GUARD_INTERVAL;
        grab.judge_parts(Origin::Physical, &key(XK_DOWN, KeyState::Pressed), now);
        now += Duration::from_millis(30);
        grab.judge_parts(Origin::Physical, &key(XK_RETURN, KeyState::Pressed), now);
        assert_eq!(
            grab.take_step(),
            Some((id, PickerStep::Move(crate::picker::keys::Motion::Down)))
        );
        assert_eq!(grab.take_step(), Some((id, PickerStep::Confirm)));

        // A card that was hidden and is shown again starts over.
        assert!(grab.restart_guard(now));
        now += Duration::from_millis(30);
        grab.judge_parts(Origin::Physical, &key(XK_RETURN, KeyState::Pressed), now);
        assert!(grab.take_step().is_none());
    }

    /// **What was typed while the core was busy is judged by when it was
    /// typed**: read late, it is no more an answer to the card than it was.
    #[test]
    fn keys_and_clicks_that_queued_behind_a_stall_answer_nothing() {
        let late = GUARD_INTERVAL * 2;
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let press = key(XK_RETURN, KeyState::Pressed);
        grab.set_input_age(late);
        grab.judge_parts(Origin::Physical, &press, t0 + late);
        assert!(grab.take_step().is_none());
        grab.set_input_age(Duration::ZERO);
        grab.judge_parts(Origin::Physical, &press, t0 + late + GUARD_INTERVAL);
        assert!(grab.take_step().is_some(), "control: the same key, on time");

        let (mut grab, _surface, _registry, _petition, t0) = armed();
        let target = center_of(&grab, Choice::Deny);
        grab.set_input_age(late);
        click(&mut grab, target, t0 + late);
        assert!(grab.take_decision().is_none());
        grab.set_input_age(Duration::ZERO);
        click(&mut grab, target, t0 + late);
        assert!(
            grab.take_decision().is_some(),
            "control: the same click, on time"
        );
    }

    /// An agent's own emulated key cannot drive the human's picker.
    #[test]
    fn an_emulated_key_cannot_drive_a_picker() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let now = awake(t0);
        assert_eq!(
            grab.judge_parts(Origin::Emulated, &key(XK_DOWN, KeyState::Pressed), now),
            Gate::Deliver,
            "agent input is the chokepoint's business, not the grab's"
        );
        assert!(grab.take_step().is_none());
    }

    /// **The deadline backstop bounds a raised picker's input seizure**, which
    /// is the only bound there is while nothing draws one.
    #[test]
    fn a_picker_stops_consuming_at_its_tickets_deadline() {
        let deadline_in = Duration::from_secs(90);
        let (mut grab, _id, t0) = picking(deadline_in);
        let past = t0 + deadline_in;
        assert_eq!(
            grab.judge_parts(Origin::Physical, &key(XK_DOWN, KeyState::Pressed), past),
            Gate::Deliver,
            "past its own deadline the obligation is dead, and no missed lower may cost the \
             human the use of their machine"
        );
        assert!(grab.take_step().is_none());
    }

    /// A designation can queue no [`Decision`], on two independent grounds.
    ///
    /// **The first is checkable and this test checks it**: the prompt
    /// `raise_picker` arms holds *no choice rectangles at all*, so there is
    /// nothing for a click to hit. Asserted on the geometry directly rather
    /// than only on the outcome, because the outcome alone is guarded by the
    /// second ground and would stay green even if the buttons came back.
    ///
    /// **The second is a type, and is deliberately not testable**:
    /// [`Decision`] carries a `PetitionId`, and a designation has none to
    /// give it. There is no constructor for one outside the registry, so a
    /// breakage that made a picker file a decision does not compile — which
    /// is a stronger statement than a failing test, and is why the assertion
    /// below is not the whole of the property.
    #[test]
    fn a_picker_can_produce_no_consent_decision() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let now = awake(t0);
        assert_eq!(
            grab.buttons(),
            Some(&[][..]),
            "a raised picker must arm no choice rectangles: a click that could hit one would \
             be a click on a card that grants nothing"
        );
        for (x, y) in [(0.0, 0.0), (450.0, 350.0), (899.0, 699.0)] {
            click(&mut grab, (x, y), now);
        }
        assert!(
            grab.take_decision().is_none(),
            "a designation has no petition to name, so no click on it may become a consent \
             decision"
        );
    }

    /// Lowering a picker releases the grab and drops its undrained steps.
    #[test]
    fn lowering_a_picker_releases_the_grab_and_its_steps() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        grab.judge_parts(
            Origin::Physical,
            &key(XK_DOWN, KeyState::Pressed),
            awake(t0),
        );
        grab.lower_picker(&mut surface);
        assert_eq!(grab.raised(), None);
        assert!(
            grab.take_step().is_none(),
            "a step drained after the picker came down would be an answer to a card that is \
             no longer there"
        );
        assert_eq!(
            grab.judge_parts(
                Origin::Physical,
                &key(XK_DOWN, KeyState::Pressed),
                awake(t0)
            ),
            Gate::Deliver,
            "with nothing raised the keyboard belongs to the app again"
        );
    }

    /// `lower_picker` is not a way to take somebody's consent card down.
    #[test]
    fn lowering_a_picker_leaves_a_raised_petition_alone() {
        let (mut grab, mut surface, _registry, petition, _t0) = armed();
        grab.lower_picker(&mut surface);
        assert_eq!(grab.raised_petition(), Some(petition));
    }

    /// A grab with the grants panel raised (P2.6.10, issue #194).
    fn listing_grants(idle: Duration) -> (ConsentGrab, Instant) {
        let mut grab = ConsentGrab::new();
        grab.set_view(VIEW);
        let t0 = t0();
        assert!(grab.raise_grants(t0 + idle, t0));
        (grab, t0)
    }

    /// The panel's keys go to the panel, are all consumed, and Escape is not
    /// one of them.
    #[test]
    fn keys_drive_the_grants_panel_and_nothing_else() {
        let (mut grab, t0) = listing_grants(Duration::from_secs(60));
        assert!(grab.raised_grants());
        assert_eq!(
            (grab.raised_petition(), grab.raised_designation()),
            (None, None)
        );
        let now = awake(t0);
        const ESCAPE: u32 = 0xff1b;
        for keysym in [XK_DOWN, ESCAPE, XK_RETURN] {
            assert_eq!(
                grab.judge_parts(Origin::Physical, &key(keysym, KeyState::Pressed), now),
                Gate::Consume
            );
        }
        assert_eq!(
            std::iter::from_fn(|| grab.take_grants_step()).collect::<Vec<_>>(),
            [
                PickerStep::Move(crate::picker::keys::Motion::Down),
                PickerStep::Confirm
            ]
        );
        assert!(grab.take_step().is_none(), "no picker was driven");
        click(&mut grab, (450.0, 350.0), now);
        assert!(grab.take_decision().is_none(), "and no petition answered");
    }

    /// A line being typed when the panel appears is not read as its answer,
    /// and an agent's keys never are.
    #[test]
    fn the_grants_panel_waits_for_the_keyboard_and_ignores_an_agent() {
        let (mut grab, t0) = listing_grants(Duration::from_secs(60));
        grab.judge_parts(Origin::Physical, &key(XK_RETURN, KeyState::Pressed), t0);
        assert!(grab.take_grants_step().is_none(), "typed at something else");
        assert_eq!(
            grab.judge_parts(
                Origin::Emulated,
                &key(XK_RETURN, KeyState::Pressed),
                awake(t0)
            ),
            Gate::Deliver,
            "an agent's key goes to its app, not to the panel"
        );
        assert!(grab.take_grants_step().is_none());
    }

    /// An abandoned panel gives the keyboard back at its deadline, and only a
    /// panel's deadline can be moved.
    #[test]
    fn the_grants_panel_gives_the_keyboard_back() {
        let idle = Duration::from_secs(60);
        let (mut grab, t0) = listing_grants(idle);
        assert!(!grab.past_deadline(t0));
        grab.extend_grants(t0 + 2 * idle);
        assert!(!grab.past_deadline(t0 + idle));
        assert!(grab.past_deadline(t0 + 2 * idle));
        assert_eq!(
            grab.judge_parts(
                Origin::Physical,
                &key(XK_DOWN, KeyState::Pressed),
                t0 + 2 * idle
            ),
            Gate::Deliver
        );

        let (mut grab, _id, t0) = picking(idle);
        grab.extend_grants(t0 + 2 * idle);
        assert!(grab.past_deadline(t0 + idle), "a ticket's deadline stands");
    }

    /// One card at a time, in every order, and neither keyboard-driven card's
    /// lowering call takes the other one down.
    #[test]
    fn the_grants_panel_replaces_no_card_and_no_card_replaces_it() {
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        let (mut grab, t0) = listing_grants(Duration::from_secs(60));
        let (mut registry, petition) = pending_petition(WirePersistence::WhileRunning);
        assert!(grab
            .raise(
                petition,
                t0,
                &mut registry,
                &mut surface,
                &mut Scratch::new().recorder,
            )
            .is_none());
        assert!(!grab.raise_picker(designation(1), t0 + Duration::from_secs(9), t0));
        assert!(!grab.raise_grants(t0 + Duration::from_secs(9), t0));
        grab.lower_picker(&mut surface);
        assert!(grab.raised_grants());

        assert!(grab.show_grants(crate::consent::tests::grants_fixture(), &mut surface));
        grab.queue_grants_step(PickerStep::Confirm);
        grab.lower_grants(&mut surface);
        assert_eq!(grab.raised(), None);
        assert!(!surface.card_is_up());
        assert!(
            grab.take_grants_step().is_none(),
            "an answer to a card that is gone answers nothing"
        );

        let (mut grab, id, t0) = picking(Duration::from_secs(90));
        assert!(!grab.raise_grants(t0 + Duration::from_secs(9), t0));
        assert!(!grab.show_grants(crate::consent::tests::grants_fixture(), &mut surface));
        grab.lower_grants(&mut surface);
        assert_eq!(grab.raised_designation(), Some(id));
    }

    /// The step queue is bounded, and says so when it drops.
    #[test]
    fn the_step_queue_is_bounded() {
        let (mut grab, id, t0) = picking(Duration::from_secs(90));
        let now = awake(t0);
        for _ in 0..(MAX_PICKER_STEPS + 8) {
            grab.judge_parts(Origin::Physical, &key(XK_DOWN, KeyState::Pressed), now);
        }
        let drained: Vec<_> = std::iter::from_fn(|| grab.take_step()).collect();
        assert_eq!(drained.len(), MAX_PICKER_STEPS);
        assert!(drained.iter().all(|(step_id, _)| *step_id == id));
    }

    /// **A raised picker really gets pixels** (P2.6.6, issue #190).
    ///
    /// `raise_picker` seizes input; `show_picker` is what puts a card behind
    /// the seizure. This drives the pair the way an embedder does — raise,
    /// then draw, then redraw as the human navigates — and checks each half.
    #[test]
    fn a_raised_picker_can_be_drawn_and_redrawn() {
        let (mut grab, _id, _t0) = picking(Duration::from_secs(90));
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        assert!(surface.prompt().is_none());

        assert!(
            grab.show_picker(crate::consent::tests::picker_fixture(), &mut surface),
            "a raised picker must be drawable"
        );
        let generation = surface.generation();

        // A redraw with the same content changes nothing visible, so an inert
        // keystroke does not re-rasterize the card.
        assert!(!grab.show_picker(crate::consent::tests::picker_fixture(), &mut surface));
        assert_eq!(surface.generation(), generation);

        // A moved cursor does.
        let mut moved = crate::consent::tests::picker_fixture();
        moved.panel.highlight = Some(4);
        assert!(grab.show_picker(moved, &mut surface));
        assert_ne!(surface.generation(), generation);

        // Lowering takes it down.
        grab.lower_picker(&mut surface);
        assert_eq!(grab.raised(), None);
        let mut view = vec![0u8; 64 * 48 * 4];
        let before = view.clone();
        surface.composite_over(&mut view, 64, 48);
        assert_eq!(view, before, "a lowered picker leaves nothing composited");
    }

    /// **Nothing but a raised picker can draw a picker card.**
    ///
    /// `show_picker`'s half of the rule `show`/`raise` keep for a petition: a
    /// surface that could be painted without the grab holding the human's
    /// input would be a security question an app can act around.
    #[test]
    fn a_picker_card_cannot_be_drawn_without_the_grab_holding_one() {
        let mut grab = ConsentGrab::new();
        grab.set_view(VIEW);
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        assert!(
            !grab.show_picker(crate::consent::tests::picker_fixture(), &mut surface),
            "nothing is raised, so there is nothing to draw"
        );
        assert_eq!(surface.generation(), 0, "and nothing was drawn");

        // A raised *petition* is not a raised picker either.
        let (mut registry, petition) = pending_petition(WirePersistence::WhileRunning);
        let t0 = t0();
        grab.raise(
            petition,
            t0,
            &mut registry,
            &mut surface,
            &mut Scratch::new().recorder,
        )
        .expect("the petition is pending");
        assert!(
            !grab.show_picker(crate::consent::tests::picker_fixture(), &mut surface),
            "a consent card must not be replaced by a picker under the human's hand"
        );
        assert!(
            surface.prompt().is_some(),
            "the petition's card is still up"
        );
    }

    /// **A picker card still produces no `Decision`, now that it paints
    /// buttons.**
    ///
    /// `raise_picker` arms an `Open` with no buttons, and the card's Confirm
    /// and Cancel are not `Choice`s — `ButtonBox::as_choice` returns `None`
    /// for both, so `Card::buttons` is empty and there is nothing for
    /// `hit_test` to find. Checked by clicking every pixel of both painted
    /// buttons, in view coordinates, and finding nothing queued.
    #[test]
    fn clicking_a_picker_cards_buttons_resolves_no_petition() {
        let (mut grab, _id, t0) = picking(Duration::from_secs(90));
        let mut surface = ConsentSurface::new(crate::consent::TrustedIndicator::for_test());
        assert!(grab.show_picker(crate::consent::tests::picker_fixture(), &mut surface));

        let card =
            crate::consent::render::rasterize_picker(&crate::consent::tests::picker_fixture());
        assert!(
            card.buttons.is_empty(),
            "a picker card must offer no petition decision"
        );
        assert_eq!(card.controls.len(), 2, "...but it does paint two buttons");
        let (ox, oy) = crate::paint::centered(card.width, card.height, VIEW.0, VIEW.1);
        let now = past_guard(t0);
        for control in &card.controls {
            let x = f64::from(ox + control.rect.x) + f64::from(control.rect.w) / 2.0;
            let y = f64::from(oy + control.rect.y) + f64::from(control.rect.h) / 2.0;
            grab.judge_parts(Origin::Physical, &motion(x, y), now);
            grab.judge_parts(Origin::Physical, &press(BTN_LEFT), now);
            grab.judge_parts(Origin::Physical, &release(BTN_LEFT), now);
        }
        assert!(
            grab.take_decision().is_none(),
            "a click on a picker card produced a petition decision, which names a \
             PetitionId a designation does not have"
        );
        assert!(
            grab.take_navigation().is_none(),
            "and it navigated no panel either: a picker is driven by the keyboard"
        );
    }
}
