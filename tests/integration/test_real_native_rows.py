# SPDX-License-Identifier: Apache-2.0
"""P2.5.7: a native app hands over rows it has not drawn (issue #416).

Shipped `vitrind` -> the shipped C shim -> the real `examples/native-demo`
binary with `--rows 10000` -> the real Python SDK over a real socket, with no
mock on any seam. A PROPERTY gate, not a milestone gate. The app draws some 17
of its 10,000 rows, and has a tree with nodes for those.

1. **The rows come from the app, and nothing on screen moves.** With a grant of
   `observe` alone, `grant.rows(node, 7000, 200)` returns rows 7,000 to 7,199.
   The frame before and after is byte-identical and the view stays at its epoch.
   The flight recorder has one `request_rows` and nothing on the pointer, and
   the app says it was asked once and sent 200 rows.
2. **A row that is not drawn cannot be clicked.** It has no bounds, and a click
   on it is `stale`. Once `find_row` has brought it on screen it can be.
3. **An app that never answers costs its own caller only.** With `--mute` the
   call raises `RowsTimedOut` after the core's 5 seconds. Until then another
   client goes on observing the same view, none of its captures waiting for as
   long as RESPONSIVE_S. A second call is told at once, for the app still owes
   the first answer.

That an answer over the bounds is refused as a tree is has component tests, for
the demo writes no such answer: `shim/tests/acceptance/native_tree.sh` and the
core's session tests.

Runs in `run.sh` like `test_real_native_tree.py`, whose realm it shares: it
needs `VITRIN_C_SHIM_BIN` and the demo built.
"""

from __future__ import annotations

import collections
import threading
import time
import unittest

import test_real_native_tree as native
from gtk4_realm import pointer_acts
from harness import capture_when_ready, whole_realm_grant

from vitrin_os import (  # noqa: E402  (needs PYTHONPATH, which run.sh sets)
    Completeness,
    RateLimited,
    RowsTimedOut,
    StaleEpoch,
)

ROWS = 10_000
#: The core gives an app 5 s (`docs/protocol/06-vitrin_view.md`).
APP_DEADLINE_S = 5.0
#: A capture that had waited for the app would have taken most of those 5 s.
RESPONSIVE_S = APP_DEADLINE_S / 2
#: A window that has just mapped still repaints. After this long without a change
#: it is at rest, and what changes later is a test's own doing.
AT_REST_S = 1.0


def request_rows_entries(core) -> list[tuple[str, int | None]]:
    """How each `request_rows` ended, and with how many rows."""
    return [(e["outcome"], e["rows"]) for e in core.entries() if e["kind"] == "rows_settled"]


class RealNativeRows(native.NativeRealm):
    def boot_list(self, *args: str):
        """The list in a realm, a grant to observe it, and the list's node, once
        the view is at rest."""
        core = self.boot("--rows", str(ROWS), *args)
        grant = whole_realm_grant(core.connect(), verbs=("observe",))
        capture_when_ready(grant, timeout=native.FIRST_TREE_S)
        since = time.monotonic()
        deadline = since + native.FIRST_TREE_S
        listed = epoch = None
        while listed is None or time.monotonic() - since < AT_REST_S:
            self.assertLess(
                time.monotonic(), deadline, f"no list at rest in the core: {listed}, epoch {epoch}"
            )
            time.sleep(0.1)
            view = grant.observe()
            listed = view.tree.find(role="list", name="Contacts")
            if view.epoch != epoch:
                epoch, since = view.epoch, time.monotonic()
        self.assertEqual(listed.rows.total, ROWS)
        self.assertLess(listed.rows.present, 60, "every row is in the tree: nothing is shown")
        return core, grant, listed

    def app_lines(self, core) -> list[str]:
        """The app's own account of what it was asked for."""
        lines = native._live(core, self.work / "core.log").splitlines()
        return [line[line.index("ROWS first=") :].strip() for line in lines if "ROWS first=" in line]

    def test_rows_come_from_the_app_with_observe_alone_and_nothing_moves(self) -> None:
        core, grant, listed = self.boot_list()
        before = grant.observe()
        started = time.monotonic()
        result = grant.rows(listed, 7000, 200)
        took = time.monotonic() - started
        after = grant.observe()

        self.assertEqual([row.text for row in result.rows], [f"Contact {n}" for n in range(7000, 7200)])
        self.assertEqual([row.index for row in result.rows], list(range(7000, 7200)))
        self.assertEqual(
            (result.total, result.missing, result.next, result.stopped), (ROWS, (), 7200, None)
        )
        self.assertEqual(result.state, Completeness.PARTIAL, "200 rows are not the whole list")
        for row in result.rows:
            self.assertFalse(row.drawn)
            self.assertIsNone(row.node.bounds)

        self.assertEqual(after.raw, before.raw, "the frame changed")
        self.assertEqual(after.epoch, before.epoch, "the view changed")
        self.assertEqual(self.app_lines(core), ["ROWS first=7000 count=200 sent=200"])
        self.assertEqual(pointer_acts(core), collections.Counter(), "something was asked for")
        self.assertEqual(request_rows_entries(core), [("ready", 200)])
        print(f"[native-rows] rows 7000 to 7199 of {ROWS} in {took:.2f} s, "
              f"{listed.rows.present} drawn", flush=True)

    def test_a_row_that_is_not_drawn_cannot_be_clicked_until_it_is(self) -> None:
        core, _, listed = self.boot_list()
        agent = whole_realm_grant(core.connect())
        (row,) = agent.rows(listed, 60, 1).rows
        self.assertEqual((row.text, row.drawn), ("Contact 60", False))
        with self.assertRaises(StaleEpoch):
            agent.click(row.node, expected_epoch=row.epoch)
        self.assertEqual(pointer_acts(core), {("click_node", "stale"): 1})

        found = agent.find_row(listed, "Contact 60", put_back=False)
        self.assertEqual((found.row.index, found.row.drawn), (60, True))
        self.assertIsNone(found.read.stopped)
        agent.click(found.row.node, expected_epoch=found.row.epoch, timeout=60.0)
        self.assertEqual(pointer_acts(core)["click_node", "allowed"], 1)

    def test_an_app_that_never_answers_costs_nobody_else(self) -> None:
        core, grant, listed = self.boot_list("--mute")
        other = whole_realm_grant(core.connect(), verbs=("observe",))
        ended: list[tuple[BaseException | None, float]] = []

        def ask() -> None:
            started = time.monotonic()
            try:
                grant.rows(listed, 7000, 200)
                ended.append((None, time.monotonic() - started))
            except Exception as error:  # judged on the test's own thread
                ended.append((error, time.monotonic() - started))

        asking = threading.Thread(target=ask)
        asking.start()
        waits = []
        while asking.is_alive():
            started = time.monotonic()
            try:
                other.observe()
                waits.append(time.monotonic() - started)
            except RateLimited as limited:
                time.sleep(limited.retry_after_ms / 1000.0)
            time.sleep(0.05)
        asking.join()

        (error, took), = ended
        self.assertIsInstance(error, RowsTimedOut, error)
        self.assertEqual((error.node_id, error.first, error.count), (listed.id, 7000, 200))
        self.assertGreater(took, APP_DEADLINE_S - 0.5)
        self.assertGreater(len(waits), 5, "the other client hardly got to look")
        self.assertLess(max(waits), RESPONSIVE_S, "the other client waited for the app")
        print(f"[native-rows] an app that never answers: typed error after {took:.1f} s, "
              f"{len(waits)} captures by another client meanwhile, the slowest "
              f"{max(waits):.2f} s", flush=True)

        ask()
        error, took = ended[-1]
        self.assertIsInstance(error, RowsTimedOut, error)
        self.assertLess(took, RESPONSIVE_S, "the app owes an answer, so nobody waits for another")
        self.assertEqual(self.app_lines(core), ["ROWS first=7000 count=200 sent=nothing"])
        self.assertEqual(request_rows_entries(core), [("timed_out", None)] * 2)


if __name__ == "__main__":
    unittest.main()
