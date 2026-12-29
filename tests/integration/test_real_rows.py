# SPDX-License-Identifier: Apache-2.0
"""P2.2.11: one SDK call reads a virtualized list (issue #415).

Shipped `vitrind` -> the real C shim -> a real app -> the real Python SDK over
a real socket, with no mock on any seam. A PROPERTY gate, not a milestone gate.
Every list here has 500 rows and nodes for 20 to 40 of them.

1. **Firefox ESR**, with the page making an element for each row that comes
   near the view, and with the page drawing other rows into the same elements;
   and **GTK 4**'s `ListView`. `grant.rows(node, count=500)` returns all 500 in
   order, says `complete`, and leaves the list where it was.
2. **Without `actuate_pointer`** the same call returns the rows that are in the
   tree, says `partial`, and asks the core for nothing on the pointer.
3. **A hand on the realm's input** in the middle of a read ends it: the result
   says so, holds the rows read so far and names the others, and nothing is
   done after the refusal.
4. **`find_row`** stops at the row it was asked for, with that row where it can
   be acted on, and a click at the epoch it was read at lands on it, by the
   app's word: in GTK 4, and in Firefox also for a row that is in the tree from
   the start and drawn under the edge of the box the list is seen in.
5. **A list that cannot be read whole** is `partial`: a GTK 4 list that takes no
   wheel, and Qt Quick's `ListView`, whose rows on the accessibility bus do not
   follow a scroll.

What was asked of the core is read from the flight recorder.

`VITRIN_ROWS_RUNS` is how often each whole read is repeated, one after the
other in one app: 1 if unset, 3 in CI. The issue asks for 20 of 20, which takes
a quarter of an hour and is run by hand.

Needs the pinned Firefox and GTK 4 with its Python bindings, so it skips in
`run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's
own step. Qt Quick comes with the toolkit pins, so `RowsInQtQuick` runs in the
`semantic-coverage` job and skips elsewhere. Where they run, a missing app
fails them.
"""

from __future__ import annotations

import collections
import os
import threading
import time
import unittest
from unittest import mock

import test_semantic_coverage as coverage
from firefox_realm import PAGES, FirefoxRealm
from gtk4_realm import SHIM_TESTS, Gtk4Realm, await_tree, pointer_acts
from harness import whole_realm_grant

from vitrin_os import Completeness, Stopped  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

PAGE = PAGES / "virtual-list.html"
GTK4_APP = SHIM_TESTS / "a11y_gtk4_list.py"
QT6_APP = SHIM_TESTS / "toolkits" / "qt6_list.py"
ROWS = 500
RUNS = int(os.environ.get("VITRIN_ROWS_RUNS") or 1)
#: One read, on a loaded runner. On an idle machine it is 15 to 40 s.
READ_S = 180.0


def the_list(tree, word: str = "Row"):
    """The list whose rows are "<word> 1", "<word> 2", ... once it has some."""
    for node in tree:
        if node.rows is not None and node.rows.present > 5:
            row = tree.children(node)[0]
            for said in (row, *tree.children(row)):
                if f"{said.name or said.value}".startswith(f"{word} "):
                    return node
    return None


def pressed(tree) -> str | None:
    """The app's word on what was clicked. A GTK 4 label has it as its name,
    and can go on with the old text as its value; a page's paragraph has a
    value only."""
    said = (node.name or node.value or "" for node in tree)
    return next((text for text in said if text.startswith("pressed: ")), None)


class Reads:
    """What the read of each list is held to."""

    def assert_finds_and_clicks(self, agent, watcher, listed, name: str, app: str) -> None:
        """`find_row` leaves the row where a click lands on it."""
        started = time.monotonic()
        found = agent.find_row(listed, name, timeout=READ_S, put_back=False)
        print(f"[rows] {app}, find_row: {name} in {time.monotonic() - started:.1f} s, "
              f"{len(found.read.rows)} rows read", flush=True)
        self.assertEqual((found.row.text, found.row.index), (name, int(name.split()[1]) - 1))
        self.assertIsNone(found.read.stopped)
        self.assertLess(len(found.read.rows), ROWS // 2, "it read on after the match")
        agent.click(found.row.node, expected_epoch=found.row.epoch, timeout=60.0)
        seen = await_tree(
            self,
            watcher,
            lambda t: pressed(t) not in (None, "pressed: nothing"),
            "the app never saw a click",
            30.0,
        )
        self.assertEqual(pressed(seen.tree), f"pressed: {name}")

    def assert_in_order(self, result, word: str) -> None:
        texts = [row.text for row in result.rows]
        self.assertEqual(texts, [f"{word} {n + 1}" for n in range(len(texts))])
        self.assertEqual([row.index for row in result.rows], list(range(len(texts))))

    def assert_reads_all(self, core, agent, watcher, word: str, app: str) -> None:
        """`RUNS` reads of the whole list, one after the other."""
        obs = watcher.observe_tree()
        listed = the_list(obs.tree, word)
        self.assertLess(listed.rows.present, 60, "every row is in the tree: nothing is shown")
        before = [node.bounds for node in obs.tree.children(listed)]
        good, took = 0, []
        for run in range(RUNS):
            steps = pointer_acts(core)["scroll", "allowed"]
            started = time.monotonic()
            result = agent.rows(listed, count=ROWS, timeout=READ_S)
            took.append(time.monotonic() - started)
            print(f"[rows] {app}, run {run + 1} of {RUNS}: {len(result.rows)} of {result.total}, "
                  f"{result.state}, stopped: {result.stopped}, put back: {result.put_back}, "
                  f"{took[-1]:.1f} s, {pointer_acts(core)['scroll', 'allowed'] - steps} wheel steps",
                  flush=True)
            with self.subTest(run=run + 1):
                self.assertEqual(len(result.rows), ROWS)
                self.assert_in_order(result, word)
                self.assertEqual(
                    (result.state, result.total, result.missing, result.next, result.stopped),
                    (Completeness.COMPLETE, ROWS, (), None, None),
                )
                self.assertTrue(result.put_back)
                tree = watcher.observe_tree().tree
                after = [node.bounds for node in tree.children(tree[listed.id])]
                self.assertEqual(after, before, "the list does not stand where it stood")
                good += 1
        print(f"[rows] {app}: {good} of {RUNS} runs read all {ROWS} rows in order, "
              f"{min(took):.1f} to {max(took):.1f} s", flush=True)
        self.assertEqual(
            {action for action, _ in pointer_acts(core)}, {"move", "scroll"},
            "a read moves the pointer and turns the wheel, and does nothing else",
        )

    def assert_reads_the_tree_only(self, core, listed, word: str) -> None:
        """The same call with `observe` alone."""
        conn = core.connect()
        result = whole_realm_grant(conn, verbs=("observe",)).rows(listed, count=ROWS)
        conn.close()
        self.assertEqual((result.state, result.stopped), (Completeness.PARTIAL, Stopped.NO_POINTER))
        self.assertEqual(len(result.rows), listed.rows.present)
        self.assert_in_order(result, word)
        self.assertEqual(result.next, len(result.rows))
        self.assertEqual(pointer_acts(core), collections.Counter(), "nothing was asked for")


class RowsInFirefox(FirefoxRealm, Reads):
    ALARM_S = 240 + int(RUNS * (READ_S + 20))

    def boot_page(self, suffix: str):
        """The page in a realm, a grant that watches it, and the list."""
        core = self.boot(PAGE, suffix)
        self.assertTrue(self.spine(core)[2].startswith("firefox"))
        watcher = whole_realm_grant(core.connect())
        obs = self.settle(
            watcher, lambda t: the_list(t, "Contact") is not None, 1.0, 120.0, "the page's list"
        )
        return core, watcher, the_list(obs.tree, "Contact")

    def check(self, suffix: str, app: str) -> None:
        core, watcher, listed = self.boot_page(suffix)
        self.assert_reads_the_tree_only(core, listed, "Contact")
        agent = whole_realm_grant(core.connect())
        self.assert_reads_all(core, agent, watcher, "Contact", f"Firefox, {app}")

    def test_all_500_rows_when_each_row_gets_a_new_element(self) -> None:
        self.check("#fresh", "new elements per row")

    def test_all_500_rows_when_the_elements_are_reused(self) -> None:
        self.check("", "elements reused")

    def test_a_row_under_the_edge_is_found_and_the_click_lands_on_it(self) -> None:
        # The tree has row 20 from the start, and the box ends above it.
        core, watcher, listed = self.boot_page("")
        self.assertEqual(listed.rows.present, 20)
        agent = whole_realm_grant(core.connect())
        self.assert_finds_and_clicks(agent, watcher, listed, "Contact 20", "Firefox")


class RowsInGtk4(Gtk4Realm, Reads):
    ALARM_S = 240 + int(RUNS * (READ_S + 20))

    def boot_rows(self, *args: str, **options: object):
        """The list app in a realm, a grant that watches it, and the list."""
        core, watcher, obs = self.boot_app(
            GTK4_APP, *args, ready=lambda t: the_list(t) is not None, what="the app's list",
            **options,
        )
        return core, watcher, the_list(obs.tree)

    def test_all_500_rows(self) -> None:
        core, watcher, listed = self.boot_rows()
        self.assert_reads_the_tree_only(core, listed, "Row")
        agent = whole_realm_grant(core.connect())
        self.assert_reads_all(core, agent, watcher, "Row", f"GTK {self.gtk4}")

    def test_a_hand_on_the_input_ends_the_read_with_what_it_has(self) -> None:
        core, _, listed = self.boot_rows(physical_input=True)
        core.physical.await_banner()
        agent = whole_realm_grant(core.connect())
        touched: list[float] = []

        def touch() -> None:
            deadline = time.monotonic() + READ_S
            while time.monotonic() < deadline:
                if pointer_acts(core)["scroll", "allowed"] >= 8:
                    core.physical.motion(500.0, 300.0)
                    touched.append(time.monotonic())
                    return
                time.sleep(0.05)

        hand = threading.Thread(target=touch)
        hand.start()
        result = agent.rows(listed, count=ROWS, timeout=READ_S)
        ended = time.monotonic()
        hand.join()

        self.assertTrue(touched, "the read ended before the hand came")
        print(f"[rows] GTK {self.gtk4}, a hand: ended {ended - touched[0]:.2f} s after it with "
              f"{len(result.rows)} rows", flush=True)
        self.assertEqual(
            (result.state, result.stopped), (Completeness.PARTIAL, Stopped.PHYSICAL_INPUT)
        )
        self.assertGreater(len(result.rows), listed.rows.present)
        self.assertLess(len(result.rows), ROWS)
        self.assert_in_order(result, "Row")
        self.assertEqual((result.missing[-1].end, result.next), (ROWS, len(result.rows)))
        self.assertFalse(result.put_back, "the list is the person's now")
        # The core holds an act off for half a second after a hand.
        self.assertLess(ended - touched[0], 2.0)
        uses = [
            (entry["input"]["action"], entry["decision"])
            for entry in core.entries()
            if entry["kind"] == "use_decision" and entry.get("verb") == "actuate_pointer"
        ]
        self.assertNotEqual(uses[-1][1], "allowed", "the last thing asked for was refused")
        self.assertTrue(all(decision == "allowed" for _, decision in uses[:-1]), uses[-5:])

    def test_a_row_is_found_and_the_click_lands_on_it(self) -> None:
        core, watcher, listed = self.boot_rows()
        agent = whole_realm_grant(core.connect())
        self.assert_finds_and_clicks(agent, watcher, listed, "Row 137", f"GTK {self.gtk4}")

    def test_a_list_that_takes_no_wheel_is_partial(self) -> None:
        core, _, listed = self.boot_rows("--deaf")
        agent = whole_realm_grant(core.connect())
        result = agent.rows(listed, count=ROWS, timeout=READ_S)
        print(f"[rows] GTK {self.gtk4}, deaf: {len(result.rows)} rows, {result.state}, "
              f"stopped: {result.stopped}", flush=True)
        self.assertGreaterEqual(pointer_acts(core)["scroll", "allowed"], 1, "the wheel was tried")
        self.assertEqual(
            (result.state, result.stopped), (Completeness.PARTIAL, Stopped.NOT_FOLLOWED)
        )
        self.assert_in_order(result, "Row")
        self.assertEqual(result.missing[-1].end, ROWS)


class RowsInQtQuick(coverage.Columns, Reads):
    def test_a_list_whose_rows_do_not_follow_is_partial(self) -> None:
        def app(pin, work):
            version, spec = coverage.app_qt6(pin, work)
            return version, {**spec, "args": [str(QT6_APP)]}

        with mock.patch.dict(coverage.APPS, {"qt6-list": app}):
            try:
                core, _, version = self.boot("qt6-list", coverage.read_pin(coverage.TOOLKITS_PIN))
            except coverage.FixtureMissing as e:
                self.fail(f"qt6: {e}")
        agent = whole_realm_grant(core.connect())
        obs = await_tree(
            self, agent, lambda t: the_list(t) is not None, "the app's list", quiet_s=1.0
        )
        result = agent.rows(the_list(obs.tree), count=ROWS, timeout=READ_S)
        print(f"[rows] Qt {version}: {len(result.rows)} rows, {result.state}, "
              f"stopped: {result.stopped}", flush=True)
        self.assertGreaterEqual(pointer_acts(core)["scroll", "allowed"], 1, "the wheel was tried")
        self.assert_in_order(result, "Row")
        if len(result.rows) < ROWS:
            self.assertEqual(result.state, Completeness.PARTIAL)
            self.assertTrue(result.missing and result.stopped)


if __name__ == "__main__":
    unittest.main()
