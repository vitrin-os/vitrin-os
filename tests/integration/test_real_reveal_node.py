# SPDX-License-Identifier: Apache-2.0
"""P2.3.9: one SDK call clicks a node that is not on screen (issue #409).

Shipped `vitrind` -> the real C shim -> a real app -> the real Python SDK over
a real socket, with no mock on any seam. A PROPERTY gate, not a milestone
gate. Three apps, one for each way the call can go:

1. **Firefox ESR** answers the ask. `grant.click(node)` on a button far below
   the fold is one `reveal_node` and one `click_node`, with no `scroll`
   request, and the page's own receipt names that button.
2. **GTK 4** does not support AT-SPI's `Component.ScrollTo`. The same call
   gets there with the wheel, and the app's own label names the row clicked.
3. **A GTK 4 app that takes no wheel either** gives `RevealFailed` within the
   timeout, and nothing is clicked.

# Two witnesses

The app says which button it was clicked on (the page's receipt line, the GTK
app's label), and every row of both is a button of its own, so a click that
landed on another row is named and not only missed. The flight recorder says
what was asked of the core: how many `reveal_node`, `scroll` and `click_node`.

The core's own answers to a `reveal_node` it does not perform (a stale epoch,
no verb, a revoked grant, a node outside a `node:` subtree) are unit tests of
crates/vitrin-core/src/enforcement.rs.

Needs the pinned Firefox and GTK 4 with its Python bindings, so it skips in
`run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's
own step, bounded to `Ran N` >= 3. There a missing app fails it.
"""

from __future__ import annotations

import time
import unittest

from firefox_realm import PAGES, FirefoxRealm, text_of
from gtk4_realm import SHIM_TESTS, Gtk4Realm, await_tree, pointer_acts
from harness import whole_realm_grant

from vitrin_os import RevealFailed  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

PAGE = PAGES / "reveal-node.html"
GTK4_APP = SHIM_TESTS / "a11y_gtk4_scroll.py"

#: The call's timeout on an app that can be reached. A quarter of it is how
#: long the SDK waits for the app before it turns the wheel, so it is far
#: longer than an agent would give: a loaded runner must not make Firefox look
#: like an app that did not answer.
TIMEOUT_S = 60.0
#: ... and on the one that cannot, where what is measured is that it ends.
DEAF_TIMEOUT_S = 20.0


class RevealInFirefox(FirefoxRealm):
    def test_one_call_clicks_a_button_far_below_the_fold_without_the_wheel(self) -> None:
        core = self.boot(PAGE)
        self.assertTrue(self.spine(core)[2].startswith("firefox"))
        # Two grants: what the agent's call costs is counted on its own.
        watcher = whole_realm_grant(core.connect())
        agent = whole_realm_grant(core.connect())
        self.settle(
            watcher,
            lambda t: t.find("button", "Pay now") is not None and text_of(t, "receipt:"),
            1.0,
            120.0,
            "the page's first tree",
        )
        obs = agent.observe_tree()
        pay = obs.tree.find("button", "Pay now")
        self.assertGreater(
            pay.bounds.y, 2 * 768, "the button must be far below the fold, or nothing is shown"
        )

        started = time.monotonic()
        agent.click(pay, expected_epoch=obs.epoch, timeout=TIMEOUT_S)
        took = time.monotonic() - started

        seen = await_tree(
            self,
            watcher,
            lambda t: text_of(t, "receipt:") not in (None, "receipt:clicked= miss=0"),
            "the page never saw a click",
            30.0,
        )
        print(f"[reveal-node] firefox: clicked in {took:.2f}s", flush=True)
        self.assertEqual(text_of(seen.tree, "receipt:"), "receipt:clicked=Pay now miss=0")
        acts = pointer_acts(core)
        self.assertEqual(
            dict(acts),
            {("reveal_node", "allowed"): 1, ("click_node", "allowed"): 1},
            "one ask and one click, and no scroll request",
        )


class RevealInGtk4(Gtk4Realm):
    def boot_list(self, *args: str):
        """The list app in a realm, and the first tree with its last row."""
        return self.boot_app(
            GTK4_APP,
            *args,
            ready=lambda t: (row := t.find("button", "Row 50")) is not None
            and row.bounds is not None
            and row.bounds.y > 768,
            what="the list's tree, with Row 50 below the window",
        )

    def test_the_same_call_reaches_a_far_row_with_the_wheel(self) -> None:
        core, agent, obs = self.boot_list()
        row = obs.tree.find("button", "Row 50")

        started = time.monotonic()
        # A quarter of this is the wait for an answer GTK 4 never gives.
        agent.click(row, expected_epoch=obs.epoch, timeout=TIMEOUT_S / 3)
        took = time.monotonic() - started

        seen = await_tree(
            self,
            agent,
            lambda t: t.find("label", "pressed: nothing") is None,
            "the app never saw a click",
            30.0,
        )
        acts = pointer_acts(core)
        print(f"[reveal-node] GTK {self.gtk4}: clicked in {took:.2f}s, "
              f"{acts['scroll', 'allowed']} wheel step(s)", flush=True)
        self.assertIsNotNone(
            seen.tree.find("label", "pressed: Row 50"),
            f"the click landed on {[n.name for n in seen.tree if 'pressed' in (n.name or '')]}",
        )
        self.assertEqual(acts["reveal_node", "allowed"], 1)
        self.assertGreaterEqual(acts["scroll", "allowed"], 1)
        self.assertEqual(acts["click_node", "allowed"], 1)

    def test_an_app_that_answers_neither_is_a_typed_error_and_no_click(self) -> None:
        core, agent, obs = self.boot_list("--deaf")
        row = obs.tree.find("button", "Row 50")

        started = time.monotonic()
        with self.assertRaises(RevealFailed) as raised:
            agent.click(row, expected_epoch=obs.epoch, timeout=DEAF_TIMEOUT_S)
        took = time.monotonic() - started

        print(f"[reveal-node] GTK {self.gtk4}, deaf: gave up in {took:.2f}s", flush=True)
        self.assertEqual(raised.exception.node_id, row.id)
        # The bound is checked between two uses, so one round trip of slack.
        self.assertLess(took, DEAF_TIMEOUT_S + 5.0)
        acts = pointer_acts(core)
        self.assertEqual(acts["reveal_node", "allowed"], 1)
        self.assertGreaterEqual(acts["scroll", "allowed"], 1, "the wheel was tried")
        self.assertEqual(
            [action for action, _ in acts if action in ("click_node", "button")], []
        )
        after = agent.observe_tree().tree
        self.assertIsNotNone(after.find("label", "pressed: nothing"), "the app saw a click")


if __name__ == "__main__":
    unittest.main()
