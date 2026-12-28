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

import collections
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

from firefox_realm import BOOTS, PAGES, REALM_SIZE, FirefoxRealm, signature, text_of
from harness import (
    REPO,
    CoreFailed,
    IntegrationTest,
    await_shims,
    exe_identity,
    file_identity,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

from test_real_actuation import WLR_ENV, _require_shim  # noqa: E402
from vitrin_os import RevealFailed, errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

SHIM_TESTS = REPO / "shim" / "tests"
PAGE = PAGES / "reveal-node.html"
GTK4_APP = SHIM_TESTS / "a11y_gtk4_scroll.py"
#: The system's interpreter: the one the distribution's GTK bindings are for.
PYTHON = "/usr/bin/python3"
GTK4_ENV = {**WLR_ENV, "GDK_BACKEND": "wayland", "GSK_RENDERER": "cairo"}

#: The call's timeout on an app that can be reached. A quarter of it is how
#: long the SDK waits for the app before it turns the wheel, so it is far
#: longer than an agent would give: a loaded runner must not make Firefox look
#: like an app that did not answer.
TIMEOUT_S = 60.0
#: ... and on the one that cannot, where what is measured is that it ends.
DEAF_TIMEOUT_S = 20.0


def pointer_acts(core) -> collections.Counter:
    """What the core was asked on the pointer facet, by action and decision."""
    return collections.Counter(
        (e["input"]["action"], e["decision"])
        for e in core.entries()
        if e["kind"] == "use_decision" and e.get("verb") == "actuate_pointer" and e.get("input")
    )


def await_tree(test, grant, ready, what: str, timeout_s: float = 120.0, quiet_s: float = 0.0):
    """The first observation `ready(tree)` holds for, once the tree has not
    changed for `quiet_s`."""
    deadline = time.monotonic() + timeout_s
    last, since = None, 0.0
    while time.monotonic() < deadline:
        try:
            obs = grant.observe_tree()
            now = signature(obs.tree) if ready(obs.tree) else None
            if now is None or now != last:
                last, since = now, time.monotonic()
            if now is not None and time.monotonic() - since >= quiet_s:
                return obs
        except errors.NoSurface:
            pass
        except errors.RateLimited as limited:
            time.sleep(limited.retry_after_ms / 1000.0)
        time.sleep(0.1)
    test.fail(f"{what}: not reached within {timeout_s:.0f}s")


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


class RevealInGtk4(IntegrationTest):
    #: The test's own ceiling, replacing the harness's 90 s.
    ALARM_S = 300

    def setUp(self) -> None:
        super().setUp()
        signal.alarm(self.ALARM_S)
        if os.environ.get("VITRIN_SKIP_FIREFOX_GATE") == "1":
            self.skipTest(
                "VITRIN_SKIP_FIREFOX_GATE=1 (explicit opt-out): both halves of this gate run "
                "in one CI step of their own"
            )
        self.shim_bin = _require_shim(self)
        probe = subprocess.run(
            [PYTHON, "-I", "-c", "import gi; gi.require_version('Gtk', '4.0');"
             "from gi.repository import Gtk;"
             "print('%d.%d.%d' % (Gtk.get_major_version(), Gtk.get_minor_version(),"
             " Gtk.get_micro_version()))"],
            capture_output=True, text=True, timeout=60,
        )
        if probe.returncode != 0:
            self.fail(
                "GTK 4's Python bindings are missing (apt: gir1.2-gtk-4.0 python3-gi), but a real "
                f"run was requested: {probe.stderr.strip()[-300:]}"
            )
        self.gtk4 = probe.stdout.strip()

    def boot_list(self, *args: str):
        """The list app in a realm, and the first tree with its last row."""
        work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-reveal-"))
        self.addCleanup(shutil.rmtree, work, ignore_errors=True)
        for attempt in range(1, BOOTS + 1):
            try:
                core = self.core(
                    size=REALM_SIZE,
                    shim=str(self.shim_bin),
                    command=PYTHON,
                    args=[str(GTK4_APP), *args],
                    env_allow=tuple(GTK4_ENV),
                    extra_env=GTK4_ENV,
                    binds=(str(SHIM_TESTS),),
                    log_file=str(work / "core.log"),
                )
                break
            except CoreFailed as e:
                if "helper_timeout" not in str(e) or attempt == BOOTS:
                    raise
                print(f"reveal-node: helper_timeout, boot {attempt} of {BOOTS}",
                      file=sys.stderr, flush=True)
                time.sleep(2.0 * attempt)
        shims = await_shims(core.pid, timeout=20.0)
        self.assertTrue(shims, "the core forked no shim")
        self.assertEqual(
            exe_identity(shims[0]),
            file_identity(self.shim_bin),
            "the realm's shim is not the C shim this gate named",
        )
        agent = whole_realm_grant(core.connect())
        obs = await_tree(
            self,
            agent,
            lambda t: (row := t.find("button", "Row 50")) is not None
            and row.bounds is not None
            and row.bounds.y > 768,
            "the list's tree, with Row 50 below the window",
            quiet_s=1.0,  # GTK lays out and moves its rows after the first tree
        )
        return core, agent, obs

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
