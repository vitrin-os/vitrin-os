# SPDX-License-Identifier: Apache-2.0
"""**What the human's window shows while the session holds their keyboard** --
the shipped `vitrind --nested`, the real C shim and a real Wayland client, in a
real X11 window, judged by the pixels of the X screen (GHSA-f7q5-r4r3-36xq).

Every other gate here runs `--headless`, which has no window: `try_redraw`, its
texture cache and its partial upload run in none of them. This one starts an
`Xvfb`, opens the nested window on it (software EGL), types with XTEST, and
reads the screen out of the framebuffer file Xvfb keeps (`-fbdir`, XWD format),
so nothing vitrind says about itself is the evidence.

## What is asserted

1. **Lock and unlock reach the whole window** while the app repaints a 32x32
   square on every frame it is given: no pixel of the app's background is left after a
   lock, none of the cover after an unlock. `damage-client` is an honest app:
   it repaints a small area and nothing else.
2. **The file picker is on screen while it takes the keys**, over that same
   repainting app: its card appears, its Cancel button ends it as `cancelled` and
   the app is back; raised again, Down and Enter hand over the file it showed.
3. **A picker the human is not answering hands over nothing**
   (GHSA-q2hq-g3ff-m3ff): not to a line being typed into the app when it
   appears, Enter included, and not to the first keys after the window was
   hidden. This is the only gate whose keys pass the guard interval: the
   injector the headless gates use puts its steps in behind it.
4. **A folder of 8192 look-alike names opens without stopping the core**
   (GHSA-qjrr-fvr4-g8hc), and an ask that can raise no card is not answered
   again at once.
5. **A principal with no grant cannot hold the human's input**
   (GHSA-grcc-x9f6-j95q): however often three connections ask again, the human's
   keys reach the app between the cards, and one place on the screen denies every
   card.
6. **The dead-man chord ends cards for good** (the same advisory): a raised file
   picker comes down, and a petition after it is `denied` with no card.

The defect needs a repaint and the lock in the same frame, so (1) arranges it by
holding the app back for a moment (`type_beside_a_repaint`). Run 14 times against
a build without the fix, it failed 13 times. The display-free and deterministic
form of the same claim is the unit test
`a_change_beside_the_apps_damage_is_uploaded_whole`.

## Not asserted

The zero-copy path (GHSA-45q9-f9p4-7gmm): it needs a GPU and a shim that sends
dmabufs, and the shipped shim attaches shm only (#253). What is presented there
is pinned by unit tests on the functions that decide it. (2) is the shm path.

Needs `VITRIN_C_SHIM_BIN`, `Xvfb` and `libXtst`. Without the shim it skips, as
the rest of the real-app ladder does; with it, a missing X tool is a failure.
"""

from __future__ import annotations

import collections
import ctypes
import os
import pathlib
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(
    os.path.abspath(__file__)))), "sdk", "python", "src"))

from harness import (  # noqa: E402
    IntegrationTest,
    descendant_named,
    exe_identity,
    file_identity,
    shims_of,
    whole_realm_grant,
)
from vitrin_os import errors, messages, protocol  # noqa: E402

WLR_ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
}

#: `shim/tests/damage_client.c`'s BACKGROUND, as RGB.
APP = (0x20, 0x40, 0x60)
#: `lock/render.rs`'s COVER_RGBA, and `consent/render.rs`'s CARD_BG.
COVER = (0x0A, 0x0B, 0x0F)
PICKER = (0x14, 0x16, 0x1C)

TOGGLES = int(os.environ.get("VITRIN_NESTED_LOCK_TOGGLES", "10"))
#: A slow machine stops here with fewer, inside the harness's own alarm.
TOGGLE_FOR_S = 45.0
#: Before the fix a debug build, which is what CI runs, stopped for over a minute.
#: What is left is reading and sorting 8192 names and drawing a card.
STALL_S = 3.0
#: How long the window may take to show a change. Generous on purpose: a slow
#: runner delivers the frame late, while the defect never delivers it -- the
#: stale texture is what the core believes is current, until the next change.
ARRIVES_S = 8.0


class Screen:
    """An Xvfb: its pixels from the framebuffer file, its keys through XTEST."""

    def __init__(self, work: pathlib.Path) -> None:
        read_end, write_end = os.pipe()
        # `-displayfd` lets the server pick a free display and say which.
        self._server = subprocess.Popen(
            ["Xvfb", "-displayfd", str(write_end), "-screen", "0", "1280x800x24",
             "-fbdir", str(work), "-nolisten", "tcp"],
            pass_fds=(write_end,), stderr=subprocess.DEVNULL,
        )
        os.close(write_end)
        with os.fdopen(read_end) as pipe:
            number = pipe.readline().strip()
        if not number:
            raise RuntimeError(f"Xvfb did not start (exit {self._server.wait()})")
        self.display = f":{number}"
        self._fb = work / "Xvfb_screen0"
        self._x = ctypes.CDLL("libX11.so.6")
        self._xtst = ctypes.CDLL("libXtst.so.6")
        self._x.XOpenDisplay.restype = ctypes.c_void_p
        self._x.XStringToKeysym.restype = ctypes.c_ulong
        self._x.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
        self._x.XKeysymToKeycode.restype = ctypes.c_ubyte
        self._x.XDefaultRootWindow.restype = ctypes.c_ulong
        self._dpy = ctypes.c_void_p(self._x.XOpenDisplay(self.display.encode()))

    def windows(self) -> list[int]:
        """The top-level windows: vitrind's, since nothing else runs here."""
        root, parent = ctypes.c_ulong(), ctypes.c_ulong()
        kids, count = ctypes.POINTER(ctypes.c_ulong)(), ctypes.c_uint()
        self._x.XQueryTree(
            self._dpy, ctypes.c_ulong(self._x.XDefaultRootWindow(self._dpy)),
            ctypes.byref(root), ctypes.byref(parent), ctypes.byref(kids), ctypes.byref(count),
        )
        return [kids[i] for i in range(count.value)]

    def focus_the_window(self) -> None:
        """Give the window the keyboard: there is no window manager to do it."""
        for window in self.windows():
            self._x.XSetInputFocus(self._dpy, ctypes.c_ulong(window), 1, ctypes.c_ulong(0))
        self._x.XSync(self._dpy, 0)

    def show_the_window(self, shown: bool) -> None:
        for window in self.windows():
            (self._x.XMapWindow if shown else self._x.XUnmapWindow)(
                self._dpy, ctypes.c_ulong(window)
            )
        self._x.XSync(self._dpy, 0)

    def key(self, name: str, down: bool) -> None:
        code = self._x.XKeysymToKeycode(self._dpy, self._x.XStringToKeysym(name.encode()))
        self._xtst.XTestFakeKeyEvent(self._dpy, code, int(down), ctypes.c_ulong(0))
        self._x.XSync(self._dpy, 0)

    def chord(self, *names: str) -> None:
        """Press the keys in order, release them in reverse."""
        for name in names:
            self.key(name, True)
        for name in reversed(names):
            self.key(name, False)

    def click(self, x: int, y: int) -> None:
        self._xtst.XTestFakeMotionEvent(self._dpy, -1, x, y, ctypes.c_ulong(0))
        for down in (1, 0):
            self._xtst.XTestFakeButtonEvent(self._dpy, 1, down, ctypes.c_ulong(0))
        self._x.XSync(self._dpy, 0)

    def shares(self) -> collections.Counter:
        """Each colour's share of the screen, over a grid of every 8th pixel."""
        seen = collections.Counter(self._grid().values())
        total = sum(seen.values())
        return collections.Counter({c: n / total for c, n in seen.items()})

    def box(self, colour: tuple[int, int, int]) -> tuple[int, int, int, int]:
        """The left, top, right and bottom of `colour`, to 8 pixels."""
        at = [place for place, seen in self._grid().items() if seen == colour]
        xs, ys = [x for x, _ in at], [y for _, y in at]
        return min(xs), min(ys), max(xs), max(ys)

    def _grid(self) -> dict[tuple[int, int], tuple[int, int, int]]:
        raw = self._fb.read_bytes()
        header = struct.unpack(">25I", raw[:100])  # XWDFileHeader
        width, height, stride, colours = header[4], header[5], header[12], header[19]
        base = header[0] + colours * 12
        seen = {}
        for y in range(0, height, 8):
            for x in range(0, width, 8):
                at = base + y * stride + x * 4
                blue, green, red = raw[at:at + 3]
                seen[(x, y)] = (red, green, blue)
        return seen

    def close(self) -> None:
        self._server.terminate()
        self._server.wait()


class NestedSession(IntegrationTest):
    """The real nested session every gate here drives."""

    CONSENT = "auto-approve"

    def setUp(self) -> None:
        super().setUp()
        named = os.environ.get("VITRIN_C_SHIM_BIN")
        if not named or os.environ.get("VITRIN_SKIP_REAL_APP"):
            self.skipTest("VITRIN_C_SHIM_BIN is not set: no real C shim to run")
        self.shim_bin = pathlib.Path(named).resolve()
        app = self.shim_bin.parent / "damage-client"
        self.assertTrue(app.exists(), f"{app} is co-built with the shim; rebuild it")
        self.assertIsNotNone(shutil.which("Xvfb"), "this gate needs Xvfb (apt: xvfb)")
        self.work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-nested-"))
        self.addCleanup(shutil.rmtree, self.work, True)
        self.root = self.work / "docs"
        self.root.mkdir()
        self.file = self.root / "alpha.txt"
        self.file.write_bytes(b"the human's file\n")

        self.screen = Screen(self.work)
        self.addCleanup(self.screen.close)
        env = {
            **WLR_ENV,
            "DISPLAY": self.screen.display,
            "WAYLAND_DISPLAY": "",
            "LIBGL_ALWAYS_SOFTWARE": "1",
        }
        self.session = self.core(
            nested=True,
            consent=self.CONSENT,
            shim=self.shim_bin,
            command=app,
            args=["--run-ms", "120000"],
            env_allow=tuple(WLR_ENV),
            extra_env=env,
            log_file=self.work / "core.log",
            picker_root=self.root,
        )
        self.assertEqual(
            exe_identity(shims_of(self.session.pid)[0]), file_identity(self.shim_bin),
            "the realm must run the real C shim",
        )
        self.await_share(APP, 0.9, "the app's first frame")
        self.screen.focus_the_window()

    def await_share(self, colour: tuple[int, int, int], least: float, what: str) -> None:
        deadline = time.monotonic() + 15.0
        while time.monotonic() < deadline:
            shares = self.screen.shares()
            if shares[colour] >= least:
                return
            time.sleep(0.05)
        self.fail(
            f"{what} never reached the window: {colour} covers {shares[colour]:.1%}, "
            f"wanted {least:.0%}; most common {shares.most_common(3)}\n{self.session.output()}"
        )


    def what_stays(self, colour: tuple[int, int, int]) -> tuple[float, float]:
        """Wait for `colour` to leave the window: the share left, and the wait."""
        began = time.monotonic()
        while True:
            left, waited = self.screen.shares()[colour], time.monotonic() - began
            if left == 0 or waited > ARRIVES_S:
                return left, waited
            time.sleep(0.02)


class NestedWindow(NestedSession):
    def type_beside_a_repaint(self, *keys: str) -> None:
        """Press `keys` so that the last one arrives while the core takes in a
        repaint of the app's, and one frame is drawn for both.

        That is the frame the defect needs, and left to chance it is rare: the
        app commits some milliseconds after each frame, in step with the core.
        So the app is held until the core has drawn everything it owes, then let
        go, and the key is pressed the moment its commit sets the core to work.
        """
        app = descendant_named(self.session.pid, "damage-client")
        self.assertIsNotNone(app, "the realm's app is gone")
        os.kill(app, signal.SIGSTOP)
        try:
            for name in keys[:-1]:
                self.screen.key(name, True)
            self.await_the_core(idle=True)
        finally:
            os.kill(app, signal.SIGCONT)
        self.await_the_core(idle=False)
        self.screen.chord(keys[-1])
        for name in reversed(keys[:-1]):
            self.screen.key(name, False)

    def await_the_core(self, *, idle: bool) -> None:
        """Until the core has slept for 0.2 s on end, or until it runs."""
        stat = pathlib.Path(f"/proc/{self.session.pid}/stat")
        deadline = slept_since = time.monotonic()
        deadline += 10.0
        while time.monotonic() < deadline:
            if stat.read_text().rsplit(")", 1)[1].split()[0] == "S":
                if idle and time.monotonic() - slept_since > 0.2:
                    return
            elif idle:
                slept_since = time.monotonic()
            else:
                return
        self.fail(f"the core never went {'idle' if idle else 'to work'}")

    def test_a_lock_and_an_unlock_reach_the_whole_window(self) -> None:
        slowest, n, began = 0.0, 0, time.monotonic()
        while n < TOGGLES and time.monotonic() - began < TOGGLE_FOR_S:
            n += 1
            for keys, leaves, what in (
                (("Control_L", "Alt_L", "Delete"), APP, "locked, and the app shows"),
                (("Return",), COVER, "unlocked, and the lock shows"),
            ):
                self.type_beside_a_repaint(*keys)
                left, took = self.what_stays(leaves)
                slowest = max(slowest, took)
                self.assertEqual(
                    left, 0, f"toggle {n}: {what} on {left:.1%} of the window {took:.0f} s later"
                )

        # The journal is written behind the frame, so give its last line a moment.
        want, deadline = (n, n), time.monotonic() + 5.0
        while (seen := self.toggles_journalled()) != want and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertEqual(
            seen, want,
            "every chord must have locked and every Return unlocked, or the pixels above "
            "were about nothing",
        )
        print(f"\n[nested-window] {n} toggles, slowest to reach the window {slowest:.2f} s")

    def toggles_journalled(self) -> tuple[int, int]:
        kinds = [entry["kind"] for entry in self.session.entries()]
        return kinds.count("session_locked"), kinds.count("session_unlocked")

    def ask(self, conn, grant) -> tuple[threading.Thread, list]:
        """`request_file` on a thread: it blocks until the human answers."""
        out: list = []

        thread = threading.Thread(
            target=lambda: out.append(conn.request_file(grant)), daemon=True
        )
        thread.start()
        return thread, out

    def answer(self, keys: tuple[str, ...], asked: tuple[threading.Thread, list]):
        """Wait until the picker is on screen, outlast its guard, press `keys` in turn."""
        self.await_share(PICKER, 0.05, "the raised file picker")
        time.sleep(0.6)  # the 500 ms guard interval
        self.assertGreater(self.screen.shares()[PICKER], 0.05, "the picker must stay drawn")
        for key in keys:
            self.screen.chord(key)
        thread, out = asked
        thread.join(15.0)
        self.assertTrue(out, f"{keys} did not answer the picker\n{self.session.output()}")
        self.await_share(APP, 0.9, "the app, once the picker is down")
        self.assertEqual(self.screen.shares()[PICKER], 0)
        return out[0]

    def test_the_picker_is_on_screen_while_it_takes_the_keys(self) -> None:
        conn = self.session.connect()
        self.addCleanup(conn.close)
        grant = whole_realm_grant(conn, verbs=("designate.file",))

        # Escape is the dead-man chord, never a picker key (`picker/keys.rs`):
        # Cancel is a button, two Tabs from the listing.
        cancelled = self.answer(("Tab", "Tab", "Return"), self.ask(conn, grant))
        self.assertIsInstance(cancelled, messages.PowerboxRefusedEvent)
        self.assertEqual(cancelled.code, protocol.PowerboxRefusal.CANCELLED)

        self.assert_given(self.answer(("Down", "Return"), self.ask(conn, grant)))

    def assert_given(self, given) -> None:
        self.assertIsInstance(given, messages.DesignatedEvent)
        self.addCleanup(os.close, given.fd)
        self.assertTrue(
            os.path.samestat(os.fstat(given.fd), self.file.stat()),
            "Enter must hand over the file of the row the picker showed",
        )

    def assert_unanswered(self, asked: tuple[threading.Thread, list], what: str) -> None:
        asked[0].join(1.0)
        self.assertEqual(asked[1], [], f"{what} answered the picker")
        self.await_share(PICKER, 0.05, "the picker, still up")

    def test_a_line_typed_into_the_app_answers_no_picker(self) -> None:
        conn = self.session.connect()
        self.addCleanup(conn.close)
        grant = whole_realm_grant(conn, verbs=("designate.file",))

        # A second file that any part of the line matches, so a picker that did
        # listen has a row for the Return to take.
        (self.root / ("e" * 200)).write_bytes(b"what was typed names this file\n")
        asked, up = None, None
        for n in range(150):
            if n == 10:
                asked = self.ask(conn, grant)
            self.screen.chord("e")
            time.sleep(0.12)
            if asked and up is None and self.screen.shares()[PICKER] > 0.05:
                up = n
            if up is not None and n > up + 8:  # past the guard interval
                break
        self.assertIsNotNone(up, "the picker never reached the window")
        self.screen.chord("Return")
        self.assert_unanswered(asked, "a line typed into the app")
        self.assert_given(self.answer(("Down", "Return"), asked))

    def test_a_picker_raised_in_a_hidden_window_waits_for_the_human(self) -> None:
        conn = self.session.connect()
        self.addCleanup(conn.close)
        grant = whole_realm_grant(conn, verbs=("designate.file",))

        self.screen.show_the_window(False)
        asked = self.ask(conn, grant)
        time.sleep(1.0)  # twice the guard interval, with nothing to see
        self.screen.show_the_window(True)
        self.screen.focus_the_window()
        self.screen.chord("Down")
        self.screen.chord("Return")
        self.assert_unanswered(asked, "a key pressed as the window came back")
        self.assert_given(self.answer(("Down", "Return"), asked))

    def test_the_dead_man_chord_takes_the_picker_down_and_ends_the_asking(self) -> None:
        conn = self.session.connect()
        self.addCleanup(conn.close)
        grant = whole_realm_grant(conn, verbs=("designate.file",))
        thread, out = self.ask(conn, grant)
        self.await_share(PICKER, 0.05, "the raised file picker")

        self.screen.key("Escape", True)
        thread.join(5.0)
        self.screen.key("Escape", False)
        self.assertTrue(out, "the chord did not end the ask\n" + self.session.output())
        self.assertEqual(out[0].code, protocol.PowerboxRefusal.TIMED_OUT)
        self.await_share(APP, 0.9, "the app, once the chord took the picker down")

        with self.assertRaises(errors.GrantDenied):
            conn.request_grant(verbs=("observe",)).await_consent()

    def test_a_folder_of_look_alikes_does_not_stop_the_core(self) -> None:
        self.file.unlink()
        for n in range(8192):
            (self.root / ("il." * 80 + f"{n:05}")).touch()
        conn, other = self.session.connect(), self.session.connect()
        self.addCleanup(conn.close)
        self.addCleanup(other.close)
        grant = whole_realm_grant(conn, verbs=("designate.file",))

        asked, slowest, until = self.ask(conn, grant), 0.0, time.monotonic() + 2.0
        while time.monotonic() < until:
            began = time.monotonic()
            other.sync()
            slowest = max(slowest, time.monotonic() - began)
        print(f"\n[nested-window] 8192 look-alikes: another client waited {slowest:.3f} s at most")
        self.assertLess(slowest, STALL_S, "another client waited for one picker to open")
        self.answer(("Tab", "Tab", "Return"), asked)

        # One name more is refused before any card. That must not be a way to
        # make the core read the folder as fast as an agent can ask.
        (self.root / "one more").touch()
        codes, until = collections.Counter(), time.monotonic() + 3.0
        while time.monotonic() < until:
            codes[conn.request_file(grant).code] += 1
            time.sleep(0.06)  # inside the grant's 20 a second
        self.assertGreater(codes[protocol.PowerboxRefusal.BUSY], 0, codes)
        self.assertLessEqual(codes[protocol.PowerboxRefusal.UNRESOLVABLE], 4, codes)


class NestedConsent(NestedSession):
    CONSENT = "interactive"
    #: Room for the cards at 0, 0, 5 and 15 s; the next is at 35 s. Each also
    #: takes about a second to answer.
    FOR_S = 22.0

    def test_an_agent_that_keeps_asking_does_not_keep_the_humans_input(self) -> None:
        stop = threading.Event()
        outcomes: collections.Counter = collections.Counter()

        def keep_asking(persistence) -> None:
            with self.session.connect() as conn:
                while not stop.is_set():
                    try:
                        grant = conn.request_grant(verbs=("observe",), persistence=persistence)
                        grant.await_consent()
                        outcomes["granted"] += 1
                    except errors.GrantResolutionError as refused:
                        outcomes[type(refused).__name__] += 1
                    stop.wait(1.1)  # the server allows one petition a second

        # Two shapes of card, two buttons and three, in turn.
        rungs = (
            protocol.Persistence.ONCE,
            protocol.Persistence.WHILE_RUNNING,
            protocol.Persistence.ONCE,
        )
        agents = [
            threading.Thread(target=keep_asking, args=(rung,), daemon=True) for rung in rungs
        ]
        for agent in agents:
            agent.start()
        self.await_share(PICKER, 0.05, "the first consent card")
        _, _, right, bottom = self.screen.box(PICKER)
        deny = (right - 180, bottom - 36)  # near the left edge of the button

        denied, sent, until = 0, 0, time.monotonic() + self.FOR_S
        while time.monotonic() < until:
            if self.screen.shares()[PICKER] > 0.05:
                time.sleep(0.6)  # the 500 ms guard interval
                self.screen.click(*deny)
                denied += 1
                self.what_stays(PICKER)
            self.screen.chord("x")
            sent += 1
            time.sleep(0.2)

        # And the off-switch: no card, for longer than a wait could still be.
        self.screen.key("Escape", True)
        time.sleep(1.5)
        self.screen.key("Escape", False)
        before, cards = outcomes["GrantDenied"], 0
        for _ in range(100):
            cards += self.screen.shares()[PICKER] > 0.05
            time.sleep(0.05)
        stop.set()
        for agent in agents:
            agent.join(5.0)

        typed = sum(
            e["kind"] == "seat_delivered" and e["event"] == "key" for e in self.session.entries()
        )
        print(f"\n[nested-window] {denied} cards denied in {self.FOR_S:.0f} s, {typed} key "
              f"events of {sent} keys typed reached the app, outcomes {dict(outcomes)}")
        self.assertEqual(outcomes["granted"], 0, "a click where Deny was allowed something")
        self.assertIn(denied, (2, 3, 4), "the waits between cards are 0, 5 and 10 s")
        # Each key typed is two events. At least a quarter of them, and not a
        # fixed number: a loaded machine types less in the same time.
        self.assertGreater(typed, sent // 2, "the human's keys must reach the app between the cards")
        self.assertEqual(cards, 0, "a card was shown after the dead-man chord")
        self.assertGreater(outcomes["GrantDenied"], before, "petitions after it must be answered")


if __name__ == "__main__":
    unittest.main()
