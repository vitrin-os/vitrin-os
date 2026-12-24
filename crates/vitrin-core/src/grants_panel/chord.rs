// SPDX-License-Identifier: MPL-2.0
//! The human's grants-panel chord (issue #194): the ninth core-owned physical
//! gesture, and the only way the panel is ever raised.
//!
//! [`crate::screenshot`]'s hook with a different consequence, on the same
//! [`ChordMatcher`] and so under the same two rules: only a physical-origin
//! key matches, and a matched press is consumed with its release. An agent
//! holding every verb there is cannot raise the panel, so it cannot use it to
//! take the human's keyboard or to learn what else is granted.

use std::cell::RefCell;
use std::rc::Rc;

use crate::chord::{ChordMatcher, ChordSpecError, ModChord};
use crate::input::{Gate, PreemptionHook, SeatInput};

/// The default `--grants-chord`.
///
/// Its trigger is the one key of the vocabulary's navigation block that no
/// other default uses, and it is not an F-key: `--drm` keeps all twelve of
/// those for the VT escape.
pub(crate) const DEFAULT_GRANTS_CHORD: &str = "ctrl+alt+home";

/// The hook's half of the gesture, which the embedder drains.
///
/// One bit rather than a queue: pressing the chord twice in one turn asks for
/// the same panel once.
#[derive(Debug)]
pub(crate) struct GrantsSignal {
    matcher: ChordMatcher<()>,
    asked: bool,
    spelling: String,
}

impl GrantsSignal {
    pub fn new(chord: ModChord) -> Result<Self, ChordSpecError> {
        Ok(Self {
            spelling: chord.spelling(),
            matcher: ChordMatcher::new(vec![(chord, ())])?,
            asked: false,
        })
    }

    /// A signal nothing writes, for a hook stack that carries no
    /// [`GrantsHook`]: a plain headless run, which has no keyboard.
    pub fn detached() -> Self {
        Self::new(
            ModChord::parse(DEFAULT_GRANTS_CHORD)
                .expect("the default grants chord is in the vocabulary"),
        )
        .expect("a single binding is never a duplicate")
    }

    /// The configured chord's spelling, for the startup log.
    pub fn spelling(&self) -> &str {
        &self.spelling
    }

    /// Whether the human is waiting for the panel.
    ///
    /// Read by the other two cards' rounds as well: neither raises anything
    /// while this is set, so the panel is what follows the card that was up
    /// when the chord was pressed, however many others are queued.
    pub fn asked(&self) -> bool {
        self.asked
    }

    /// The panel is up, or the human cannot see one.
    pub fn answered(&mut self) {
        self.asked = false;
    }

    /// Forget the modifier bits, the consumed set and an undrained press
    /// across a seat pause ([`ChordMatcher::forget_physical_state`]).
    pub fn forget_physical_state(&mut self) {
        self.matcher.forget_physical_state();
        self.asked = false;
    }

    #[cfg(test)]
    pub(crate) fn ask_for_test(&mut self) {
        self.asked = true;
    }
}

/// The armed signal for one session, and the startup line that names its chord:
/// it is a key the core takes away from every app.
///
/// The chord was parsed, and checked against every other core chord, at
/// startup (`main`).
pub(crate) fn armed_signal(chord: ModChord) -> Rc<RefCell<GrantsSignal>> {
    let signal = GrantsSignal::new(chord).expect("a single binding is never a duplicate");
    tracing::info!(
        chord = signal.spelling(),
        "grants panel armed: the chord lists every live grant and every file or folder \
         handed over under one, and revokes one grant at a time. It is CONSUMED in every realm. \
         Pressed while another card is up, it brings the panel up next"
    );
    Rc::new(RefCell::new(signal))
}

/// The grants-panel chord attached at the router's preemption hook point.
///
/// Stacked **inside the lock**, so whoever is standing at a locked session can
/// neither read nor revoke its grants, and **outside the consent grab**, which
/// takes every key while a card is up: an agent that keeps one card up after
/// another would otherwise keep the human from the panel that revokes it. It
/// takes one chord's trigger and forwards every `observe`, so it delays no
/// dead-man hold and answers no card.
pub(crate) struct GrantsHook<H: PreemptionHook> {
    signal: Rc<RefCell<GrantsSignal>>,
    inner: H,
}

impl<H: PreemptionHook> GrantsHook<H> {
    pub fn new(signal: Rc<RefCell<GrantsSignal>>, inner: H) -> Self {
        Self { signal, inner }
    }
}

impl<H: PreemptionHook> PreemptionHook for GrantsHook<H> {
    /// Modifier tracking only, and unconditional: a release an outer gate
    /// swallowed must still clear its bit.
    fn observe(&mut self, input: &SeatInput) {
        self.signal.borrow_mut().matcher.observe(input);
        self.inner.observe(input);
    }

    fn gate(&mut self, input: &SeatInput) -> Gate {
        let verdict = {
            let mut signal = self.signal.borrow_mut();
            let (gate, fired) = signal.matcher.gate(input);
            signal.asked |= fired.is_some();
            gate
        };
        match verdict {
            Gate::Consume => Gate::Consume,
            Gate::Deliver => self.inner.gate(input),
        }
    }

    fn attention(&self) -> Option<Rc<RefCell<crate::attention::AttentionSignal>>> {
        self.inner.attention()
    }

    fn clipboard(&self) -> Option<Rc<RefCell<crate::clipboard::ClipboardSignal>>> {
        self.inner.clipboard()
    }

    fn screenshot(&self) -> Option<Rc<RefCell<crate::screenshot::ScreenshotSignal>>> {
        self.inner.screenshot()
    }

    fn grants_panel(&self) -> Option<Rc<RefCell<GrantsSignal>>> {
        Some(Rc::clone(&self.signal))
    }

    fn backlight(&self) -> Option<Rc<RefCell<crate::backlight::BacklightSignal>>> {
        self.inner.backlight()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputRouter, KeySource, NoopHook, SeatInputKind};
    use vitrin_protocol::generated::vitrin_shim_seat::KeyState;

    const CTRL_L: u32 = 0xffe3;
    const ALT_L: u32 = 0xffe9;
    const HOME: u32 = 0xff50;
    const KEY_LEFTCTRL: u32 = 29;
    const KEY_LEFTALT: u32 = 56;
    const KEY_HOME: u32 = 102;

    fn signal() -> Rc<RefCell<GrantsSignal>> {
        armed_signal(ModChord::parse(DEFAULT_GRANTS_CHORD).expect("the default parses"))
    }

    type Router = InputRouter<GrantsHook<NoopHook>>;

    fn router(signal: &Rc<RefCell<GrantsSignal>>) -> Router {
        let mut router = InputRouter::detached(GrantsHook::new(Rc::clone(signal), NoopHook));
        let _owed = router.bind_to(&crate::grants::RealmId::new("realm-0"));
        router
    }

    /// Route one key through the production intake, and say how many events
    /// reached the realm.
    fn route(router: &mut Router, evdev: u32, state: KeyState) -> usize {
        crate::input::physical_key(evdev, None, state)
            .into_iter()
            .filter(|input| {
                router
                    .route_physical(input.clone(), (640u32, 480u32).into(), Some((640, 480)))
                    .is_some()
            })
            .count()
    }

    #[test]
    fn the_default_chord_parses_and_a_detached_signal_never_fires() {
        let signal = GrantsSignal::detached();
        assert_eq!(signal.spelling(), DEFAULT_GRANTS_CHORD);
        assert!(!signal.asked());
    }

    /// The chord asks once, and the app never learns it happened. The app
    /// keeps its modifiers and its own Home key.
    #[test]
    fn the_chord_asks_for_the_panel_and_the_app_keeps_a_bare_home() {
        let signal = signal();
        let mut router = router(&signal);
        let delivered: usize = [
            (KEY_LEFTCTRL, KeyState::Pressed),
            (KEY_LEFTALT, KeyState::Pressed),
            (KEY_HOME, KeyState::Pressed),
            (KEY_HOME, KeyState::Released),
            (KEY_LEFTALT, KeyState::Released),
            (KEY_LEFTCTRL, KeyState::Released),
        ]
        .into_iter()
        .map(|(key, state)| route(&mut router, key, state))
        .sum();
        assert_eq!(delivered, 4, "the modifiers' halves, never the trigger's");
        assert!(signal.borrow().asked());
        signal.borrow_mut().answered();

        assert_eq!(route(&mut router, KEY_HOME, KeyState::Pressed), 1);
        assert!(!signal.borrow().asked());
    }

    /// An agent's emulated keys spell the chord perfectly and raise nothing,
    /// also when the human is the one holding the modifiers.
    #[test]
    fn an_emulated_chord_can_never_raise_the_panel() {
        let signal = signal();
        let mut hook = GrantsHook::new(Rc::clone(&signal), NoopHook);
        let mut emulate = |keysym, state| {
            let input = SeatInput::emulated(SeatInputKind::Key {
                source: KeySource::Keysym,
                keysym,
                state,
            });
            hook.observe(&input);
            assert_eq!(hook.gate(&input), Gate::Deliver, "the app still sees it");
        };
        for keysym in [CTRL_L, ALT_L, HOME] {
            emulate(keysym, KeyState::Pressed);
        }
        assert!(!signal.borrow().asked());

        let mut hook = GrantsHook::new(Rc::clone(&signal), NoopHook);
        for evdev in [KEY_LEFTCTRL, KEY_LEFTALT] {
            for input in crate::input::physical_key(evdev, None, KeyState::Pressed) {
                hook.observe(&input);
                hook.gate(&input);
            }
        }
        let input = SeatInput::emulated(SeatInputKind::Key {
            source: KeySource::Keysym,
            keysym: HOME,
            state: KeyState::Pressed,
        });
        hook.observe(&input);
        assert_eq!(hook.gate(&input), Gate::Deliver);
        assert!(
            !signal.borrow().asked(),
            "an agent cannot borrow the human's held modifiers to complete the chord"
        );
    }

    /// After a seat pause the human's next bare Home is a Home, and a press
    /// nobody drained does not raise a card on their return.
    #[test]
    fn a_seat_pause_forgets_the_modifiers_and_the_undrained_press() {
        let signal = signal();
        let mut router = router(&signal);
        for key in [KEY_LEFTCTRL, KEY_LEFTALT, KEY_HOME] {
            route(&mut router, key, KeyState::Pressed);
        }
        signal.borrow_mut().forget_physical_state();
        assert!(!signal.borrow().asked());
        assert_eq!(route(&mut router, KEY_HOME, KeyState::Pressed), 1);
        assert!(!signal.borrow().asked());
    }
}
