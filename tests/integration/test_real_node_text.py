# SPDX-License-Identifier: Apache-2.0
"""Text under a `node:` grant stays in the granted field (GHSA-5w2m-3xjh-843c).

Real `vitrind` -> real `vitrin-shim` -> a real GTK 3 form of three entries
(`gtk-form-probe`, shim/tests/gtk_form_probe.c), driven by the real SDK, with
no mock on any seam. A PROPERTY gate, not a milestone gate.

A `node:` grant's text is judged once, against the element that holds focus.
A Tab inside the text moves GTK's focus to the next entry, so everything after
it would land in a field the grant does not reach. The core refuses such a text
whole, on both text requests, and a text that goes on after a newline with it.

The app is the witness: it prints the contents of all three entries after every
change. The last step is the control. The same Tab under a whole-realm grant
does move the text into the next entry, so an app in which Tab goes nowhere
cannot pass this gate.

Skips without a built C shim or without GTK 3 at the shim's configure time, on
`test_real_actuation.py`'s terms.
"""

from __future__ import annotations

import pathlib
import time
import unittest

from harness import IntegrationTest, require_binaries, whole_realm_grant

require_binaries()

import vitrin_os  # noqa: E402  (needs PYTHONPATH, which run.sh sets)
from test_real_actuation import WLR_ENV, _require_shim, _resolve_sibling  # noqa: E402
from vitrin_os import click, errors, type_into  # noqa: E402

APP_ENV = {**WLR_ENV, "GDK_BACKEND": "wayland"}


class RealNodeScopedText(IntegrationTest):
    def setUp(self) -> None:
        super().setUp()
        self.shim_bin = _require_shim(self)
        app = _resolve_sibling(self.shim_bin, "gtk-form-probe", "VITRIN_GTK_FORM_APP")
        if app is None:
            self.skipTest(
                "no gtk-form-probe beside the C shim (GTK 3 dev headers absent at `meson setup`). "
                "shim/ci/install-deps.sh installs them, so CI builds it."
            )
        self.app_bin = str(pathlib.Path(app).resolve())

    def _await(self, what, probe, timeout=30.0):
        """Poll `probe` until it returns something true, and return that."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                got = probe()
            except (errors.NoSurface, errors.StaleEpoch):
                got = None
            except errors.RateLimited as limited:
                time.sleep(limited.retry_after_ms / 1000.0)
                got = None
            if got:
                return got
            time.sleep(0.1)
        self.fail(f"{what} within {timeout:.0f}s. The app said: {self._receipts()}")

    def _receipts(self) -> list[str]:
        return [
            ln
            for ln in self.running.app_output().splitlines()
            if ln.startswith(("FORM ", "ACTIVATE "))
        ]

    def test_text_under_a_node_grant_stays_in_its_field(self) -> None:
        core = self.running = self.core(
            size="640x480",
            shim=str(self.shim_bin),
            command=self.app_bin,
            args=["--run-ms", "80000"],
            env_allow=tuple(APP_ENV),
            extra_env=APP_ENV,
        )
        owner = whole_realm_grant(core.connect())

        def field(name):
            return lambda: owner.observe_tree().tree.find(name=name)

        nick = self._await("no Nickname entry in the tree", field("Nickname"))
        self._await("no Card number entry in the tree", field("Card number"))

        def focus_nick():
            seen = owner.observe_tree()
            if any(s.name == "FOCUSED" for s in seen.tree.find(name="Nickname").states):
                return True
            owner.actuate(click(nick.id), expected_epoch=seen.epoch)
            time.sleep(0.5)
            return False

        self._await("Nickname never took focus", focus_nick)

        conn = core.connect()
        agent = conn.request_grant(
            resource=f"node:{nick.id}",
            verbs=("observe", "actuate.text"),
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()
        self.assertEqual(
            [n.name for n in agent.observe_tree().tree],
            ["Nickname"],
            "the agent's grant must reach the one entry and no other",
        )

        # An admitted use between two refusals, because the same refusal twice
        # in a row is voiced once.
        for send in (
            lambda _: agent.text.type("x\t4111\tDE00\n"),
            lambda _: agent.text.type("x\n4111"),
            lambda epoch: agent.actuate(type_into(nick.id, "x\t4111"), expected_epoch=epoch),
        ):
            epoch = agent.observe_tree().epoch
            with self.assertRaises(errors.NotGranted):
                send(epoch)

        # A text that stays is delivered, its closing newline included. It is
        # also the fence: the app reads its input in order, so once this has
        # landed, anything the three texts above delivered has landed too.
        agent.text.type("safe\n")
        self._await(
            "the admitted text never landed", lambda: "ACTIVATE Nickname" in self._receipts()
        )
        self.assertEqual(
            [ln for ln in self._receipts() if ln.startswith("FORM ")][-1],
            "FORM nick=safe card= iban=",
            "only the admitted text may be in the form, and only in Nickname",
        )
        self.assertFalse(
            [ln for ln in self._receipts() if "4111" in ln or "DE00" in ln],
            "a refused text must deliver nothing at all",
        )

        # The control: in this app a Tab does leave the entry.
        owner.text.type("\tcontrol")
        self._await(
            "Tab under a whole-realm grant never reached the next entry",
            lambda: any("card=control " in ln for ln in self._receipts()),
        )


if __name__ == "__main__":
    unittest.main()
