# SPDX-License-Identifier: Apache-2.0
"""P2.3.10 (#411), a gate of M2.4: an agent works off screen and never scrolls.

Shipped `vitrind` -> the real C shim -> a real app -> the real Python SDK over
a real socket, with no mock on any seam. The parts of reading and acting off
screen have their own gates (`test_real_long_text.py`, `test_real_reveal_node.py`,
`test_real_rows.py`), and each can pass while an agent still has to scroll.
This one is the whole of an agent's work in one app, on Firefox ESR, GTK 4 and
GPUI (AccessKit): the apps of the coverage matrix, with a 438,000-byte text in
the form and two lists of 500 rows beside it.

# What each run does, in an app of its own

1. It reads a line near the end of the text, through the SDK's text page.
2. It edits that line. An agent has no key and no request that puts the caret
   somewhere, so it uses the app's own way there, as a person would: it types
   the line's number into the app's "Go to line". Then it types into the text.
3. It presses a far row of the list that has every row in the tree
   ("Messages"): `Grant.click`, which brings the row into view first.
4. It finds a far row of the virtualized list ("Contacts"), which is not in the
   tree, with `Grant.find_row`, and presses it.

# What is asserted

* **The app's receipt is the evidence.** The app itself shows which row was
  clicked and what the line under its caret holds now, from its own handlers,
  and both have to be what the agent meant. The edit is also read back: the
  whole text is the old one with that one line changed.
* **The test never scrolls.** Only the SDK's reveal and its list walk can so
  much as name `PointerActuator.scroll`: anywhere else it raises, whoever would
  call it in the end (`OnlyTheSdkScrolls`). The SDK's own are counted, and the
  flight recorder has to hold exactly that many, so no other way to the core was
  used.
* **In Firefox the text and the full list take no `scroll` at all**, by the
  flight recorder. How many each part takes is printed for each app.

`VITRIN_NO_SCROLL_RUNS` is how often this is done in each app, each time in a
new realm, on another line and other rows: 1 if unset, 3 in CI. The issue asks
for 20 of 20, which is run by hand.

It runs where the fixtures are, in CI's `semantic-coverage` job, and skips
elsewhere for that module's reason. A fixture that is missing there fails.
"""

from __future__ import annotations

import os
import signal
import sys
import time
import unittest
from functools import partial
from unittest import mock

import test_semantic_coverage as coverage
from gtk4_realm import await_tree

from vitrin_os import NodeState, StaleEpoch, type_into, viewport  # noqa: E402  (needs PYTHONPATH)
from vitrin_os.client import PointerActuator  # noqa: E402
from vitrin_os.protocol import Axis  # noqa: E402
from vitrin_os.viewport import patiently  # noqa: E402

RUNS = int(os.environ.get("VITRIN_NO_SCROLL_RUNS") or 1)
#: From an act to the app's word on it in the agent's tree, on a loaded runner.
ACT_S = 60.0
#: One run after its boot, as long as its worst case: the waits and the acts
#: that are repeated, at most ACT_S each, and the search of a list.
RUN_S = 12 * ACT_S + coverage.READ_S


class OnlyTheSdkScrolls:
    """Inside this `with`, any code that takes the pointer's `scroll` raises,
    but the SDK's reveal and its list walk, and `sent` counts what those had the
    core do.

    It is the look-up that is judged and not the call: the SDK calls what it is
    handed too (`patiently`), and that would make a test's scroll its own."""

    MAY = ("vitrin_os.viewport", "vitrin_os.listwalk")

    def __enter__(self) -> OnlyTheSdkScrolls:
        self.sent = 0
        self._real = PointerActuator.scroll
        self._patch = mock.patch.object(PointerActuator, "scroll", self)
        self._patch.start()
        return self

    def __get__(self, actuator, _=None):
        taker = sys._getframe(1).f_globals["__name__"]
        if taker not in self.MAY:
            raise AssertionError(f"{taker} scrolls: that is the SDK's to do")

        def scroll(*args, **kwargs):
            self._real(actuator, *args, **kwargs)  # raises what the core refused
            self.sent += 1

        return scroll

    def __exit__(self, *_) -> None:
        self._patch.stop()


class TheBan(unittest.TestCase):
    """Runs everywhere: the ban is watched refusing what it is there for."""

    def setUp(self) -> None:
        self.conn = mock.Mock()
        self.pointer = PointerActuator(self.conn, 7, mock.Mock())

    def test_a_scroll_from_the_test_raises(self) -> None:
        for how, scroll in {
            "called": lambda: self.pointer.scroll(Axis.VERTICAL, 120),
            "handed to the SDK to call": lambda: patiently(
                partial(self.pointer.scroll, Axis.VERTICAL, 120), 0.0),
            "taken from the class": lambda: PointerActuator.scroll(
                self.pointer, Axis.VERTICAL, 120),
        }.items():
            with self.subTest(how), OnlyTheSdkScrolls() as ban:
                with self.assertRaisesRegex(AssertionError, "that is the SDK's to do"):
                    scroll()
                self.assertEqual(ban.sent, 0)
        self.conn._send.assert_not_called()

    def test_a_scroll_from_the_sdk_is_counted_and_sent(self) -> None:
        with OnlyTheSdkScrolls() as ban:
            # As if it stood in viewport.py, where the SDK's reveal takes it.
            eval("pointer.scroll", vars(viewport), {"pointer": self.pointer})(Axis.VERTICAL, 120)
        self.assertEqual(ban.sent, 1)
        self.conn._send.assert_called_once()


def said(tree, prefix: str) -> str | None:
    """What the app's label that starts with `prefix` says. A GTK 4 label can
    go on with its old text as its value, so a name counts first."""
    texts = (node.name or node.value or "" for node in tree)
    return next((text for text in texts if text.startswith(prefix)), None)


class NoScroll(coverage.Columns):
    def await_word(self, agent, prefix: str, want: str) -> None:
        """Wait for the app to say `want`, or fail with what it says instead."""
        last, deadline = None, time.monotonic() + ACT_S
        while time.monotonic() < deadline:
            obs = coverage.observe(agent)
            if obs is not None:
                last = said(obs.tree, prefix)
                if last == want:
                    return
            time.sleep(0.1)
        self.assertEqual(last, want, "the app's own word on what was done to it")

    def act(self, agent, do) -> None:
        """`do(obs)` with a new observation, and again when the core refuses it
        as stale: a node that changed or moved since. A refused act did nothing,
        and looking again is what the SDK leaves to the agent."""
        deadline = time.monotonic() + ACT_S
        while True:
            obs = await_tree(self, agent, lambda _: True, "no tree", ACT_S)
            try:
                return do(obs)
            except StaleEpoch:
                self.stale += 1
                if time.monotonic() > deadline:
                    raise

    def type(self, agent, node, text: str) -> None:
        """Type into `node`, once the focus is there."""
        await_tree(self, agent, lambda t: NodeState.FOCUSED in t[node.id].states,
                   f"{node} never had the focus", ACT_S)
        self.act(agent, lambda obs: patiently(
            partial(agent.actuate, type_into(node.id, text), expected_epoch=obs.epoch),
            time.monotonic() + ACT_S))

    def one_run(self, ban, key: str, pin: dict, run: int) -> tuple[str, list[int]]:
        """The whole of it in one app; how many scrolls each part took."""
        self.stale = 0
        core, agent, obs, version = self.boot_far(key, pin)
        signal.alarm(int(RUN_S))
        lines = coverage.document().splitlines()
        # Another line and other rows in each run, all far from where the app
        # starts: up to 20 runs stay on the text's last pages and in the lists.
        n = len(lines) - 3 - 11 * run
        message = f"Message {coverage.LIST_ROWS - 7 - 13 * run}"
        contact = f"Contact {120 + 19 * run}"
        scrolls = [0]

        # 1. Read a line near the end.
        notes = coverage.notes_of(obs.tree)
        self.assertEqual(obs.tree.text(notes, start_line=n, lines=1).text, lines[n - 1] + "\n")

        # 2. Edit it.
        field = obs.tree.find("text_input", "Go to line")
        self.act(agent, lambda obs: agent.click(field, expected_epoch=obs.epoch))
        self.type(agent, field, f"{n}\n")
        self.type(agent, notes, f" edited in run {run + 1}")
        lines[n - 1] += f" edited in run {run + 1}"
        self.await_word(agent, "line ", f"line {n}: {lines[n - 1]}")
        obs = await_tree(self, agent, lambda t: lines[n - 1] in coverage.read_text(t, t[notes.id]),
                         "the edit is not in the tree", ACT_S)
        self.assertEqual(coverage.read_text(obs.tree, obs.tree[notes.id]).splitlines(), lines)
        scrolls.append(coverage.scroll_acts(core))

        # 3. Press a far row of the list that is all in the tree.
        messages = obs.tree.find("list", "Messages")
        self.assertEqual(messages.rows.present, coverage.LIST_ROWS)
        row = coverage.row_of(obs.tree, messages, message)
        self.act(agent, lambda obs: agent.click(row, expected_epoch=obs.epoch, timeout=ACT_S))
        self.await_word(agent, "pressed: ", f"pressed: {message}")
        scrolls.append(coverage.scroll_acts(core))

        # 4. Find a far row of the virtualized one, and press it.
        contacts = obs.tree.find("list", "Contacts")
        self.assertLess(contacts.rows.present, 60, "every row is in the tree: nothing is shown")

        def find_and_press(_) -> None:
            found = agent.find_row(contacts, contact, timeout=coverage.READ_S, put_back=False)
            self.assertIsNotNone(found.row, f"{contact} was not found: {found.read.stopped}")
            self.assertIsNone(found.read.stopped)
            agent.click(found.row.node, expected_epoch=found.row.epoch, timeout=ACT_S)

        self.act(agent, find_and_press)
        self.await_word(agent, "pressed: ", f"pressed: {contact}")
        scrolls.append(coverage.scroll_acts(core))

        self.assertEqual(scrolls[-1], ban.sent,
                         "the recorder's scrolls are not the ones the SDK sent")
        core.terminate()
        took = [after - before for before, after in zip(scrolls, scrolls[1:])]
        print(f"[no-scroll] {key} ({version}), run {run + 1} of {RUNS}: line {n} edited, "
              f"{message} and {contact} pressed; scroll acts: {took[0]} for the text, "
              f"{took[1]} for the full list, {took[2]} for the virtualized one; "
              f"{self.stale} acts repeated as stale", flush=True)
        return version, took

    def check_app(self, key: str) -> list[list[int]]:
        pin = coverage.read_pin(coverage.TOOLKITS_PIN)
        runs, version = [], ""
        for run in range(RUNS):
            with self.subTest(run=run + 1):
                try:
                    with OnlyTheSdkScrolls() as ban:
                        version, took = self.one_run(ban, key, pin, run)
                except coverage.FixtureMissing as e:
                    self.fail(f"{key}: {e}")
                runs.append(took)
        spread = [f"{min(part)} to {max(part)}" for part in zip(*runs)]
        print(f"[no-scroll] {key} ({version}): {len(runs)} of {RUNS} runs match the app's "
              f"receipts; scroll acts in a run, for the text, the full list and the "
              f"virtualized one: {', '.join(spread)}", flush=True)
        return runs

    def test_firefox(self) -> None:
        for took in self.check_app("firefox"):
            self.assertEqual(took[:2], [0, 0], "Firefox shows a row when it is asked to")

    def test_gtk4(self) -> None:
        self.check_app("gtk4")

    def test_gpui(self) -> None:
        self.check_app("gpui")


if __name__ == "__main__":
    unittest.main()
