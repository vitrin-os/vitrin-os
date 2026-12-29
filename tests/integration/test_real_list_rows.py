# SPDX-License-Identifier: Apache-2.0
"""P2.1.12: the tree says how many rows a list has (issue #414).

Shipped `vitrind` -> the real C shim -> the pinned Firefox ESR -> the real
Python SDK over a real socket, with no mock on any seam. A PROPERTY gate, not
a milestone gate.

The page (shim/tests/firefox/pages/virtual-list.html) has two lists. One is
virtualized: 500 rows, 20 of them drawn, and it says so with `aria-setsize`.
The other is plain and whole, and says nothing. An agent has to read the first
as 20 of 500 and be told, when it looks for a row that is not drawn, which list
may have it. It has to read the second as unknown: Firefox puts its own count of
the elements in the same attribute, and a virtualized list whose page declares
nothing would say the same.

Then the first is scrolled. The page draws other rows into the same 20 elements,
and nothing on the accessibility bus says that a row's place changed.

Skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the
`integration` job's own step, bounded to `Ran N` >= 1. There a missing Firefox
fails it.
"""

from __future__ import annotations

import unittest
import warnings

from firefox_realm import PAGES, FirefoxRealm
from harness import require_binaries, whole_realm_grant

require_binaries()

from vitrin_os import Axis, PartialSearch  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

PAGE = PAGES / "virtual-list.html"
ROWS, DRAWN = 500, 20


def contacts(tree) -> list[tuple[str | None, int | None]]:
    """The drawn rows of the virtualized list: name and place."""
    found = [n for n in tree if n.name == "Contacts" and n.rows is not None]
    return [(r.name, r.position_in_set) for r in tree.children(found[0])] if found else []


def said(first: int) -> list[tuple[str, int]]:
    """What the drawn rows say when the first of them is row `first`, from 0."""
    return [(f"Contact {n + 1}", n) for n in range(first, first + DRAWN)]


class ListRows(FirefoxRealm):
    def test_a_virtualized_list_says_20_of_500_and_a_silent_one_is_unknown(self) -> None:
        core = self.boot(PAGE)
        self.assertTrue(self.spine(core)[2].startswith("firefox"))
        agent = whole_realm_grant(core.connect())
        tree = self.settle(
            agent, lambda t: contacts(t) == said(0), 1.0, 120.0, "the page's lists"
        ).tree

        drawn, plain = tree.find("list", "Contacts"), tree.find("list", "Fruits")
        print(f"[list-rows] Contacts: {drawn.rows}, {drawn.rows.state}; "
              f"Fruits: {plain.rows}, {plain.rows.state}", flush=True)
        self.assertEqual((str(drawn.rows), drawn.rows.state), (f"{DRAWN} of {ROWS}", "partial"))
        self.assertEqual((plain.rows.present, plain.rows.state), (8, "unknown"))

        with self.assertWarns(PartialSearch) as raised:
            self.assertIsNone(tree.find("list_item", "Contact 400"))
        self.assertIn(drawn, raised.warning.lists)
        self.assertNotIn(plain, raised.warning.lists)
        with warnings.catch_warnings():
            warnings.simplefilter("error")
            self.assertIsNotNone(tree.find("list_item", "Contact 20"))

        # Two notches down; how far that is, the browser says. A wheel turned
        # before any press may not scroll the page (test_real_node_stability.py),
        # so the row, which does nothing, is pressed first.
        self.click(agent, tree, tree.find("list_item", "Contact 5"))
        self.settle(
            agent, lambda t: contacts(t) == said(0), 1.0, 60.0, "the lists after a press"
        )
        agent.pointer.scroll(Axis.VERTICAL, 240)
        after = self.settle(
            agent,
            lambda t: (rows := contacts(t)) != said(0)
            and all(name == f"Contact {place + 1}" for name, place in rows if place is not None)
            and None not in [place for _, place in rows],
            1.0,
            60.0,
            "the scrolled list, each row at its own place",
        ).tree
        first = contacts(after)[0][1]
        print(f"[list-rows] scrolled: rows {first + 1} to {first + DRAWN}", flush=True)
        self.assertGreater(first, 0)
        self.assertEqual(contacts(after), said(first))
        self.assertEqual(str(after.find("list", "Contacts").rows), f"{DRAWN} of {ROWS}")


if __name__ == "__main__":
    unittest.main()
