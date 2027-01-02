# SPDX-License-Identifier: Apache-2.0
"""Component test of how long `egress_probe.py` gives a program, and of what the
ssh-localhost gate asks of it for a walk of the disk.

Starts no core and no realm. The gate itself is `test_real_ssh_localhost.py`.
"""

from __future__ import annotations

import contextlib
import io
import subprocess
import sys
import unittest
from unittest import mock

import egress_probe
import test_real_ssh_localhost as gate

SLOW = [sys.executable, "-c", "import time; time.sleep(1); print('done')"]


class HowLongAProgramMayTake(unittest.TestCase):
    def test_an_order_that_does_not_say_gets_the_default(self) -> None:
        with mock.patch.object(egress_probe, "RUN_S", 0.1):
            with self.assertRaises(subprocess.TimeoutExpired):
                egress_probe.run({"run": SLOW})

    def test_an_order_may_ask_for_longer(self) -> None:
        with mock.patch.object(egress_probe, "RUN_S", 0.1):
            self.assertEqual(egress_probe.run({"run": SLOW, "within": 60})["status"], 0)

    def test_an_order_may_ask_for_less(self) -> None:
        with self.assertRaises(subprocess.TimeoutExpired):
            egress_probe.run({"run": SLOW, "within": 0.1})


class HowLongTheGateWaits(unittest.TestCase):
    def asked(self, call) -> tuple[dict, float]:
        """The order `call` leaves the probe, and how long the gate waits for it."""
        realm = gate.RealSshLocalhost("test_nothing_on_the_host_can_be_reached_from_a_realm")
        report = {"started": 0.0, "ended": 95.0, "status": 0, "stdout": "", "stderr": ""}
        self.said = io.StringIO()
        with (
            mock.patch.object(realm, "order", return_value=1) as order,
            mock.patch.object(realm, "report", return_value=report) as waited,
            contextlib.redirect_stdout(self.said),
        ):
            call(realm)
        return order.call_args.kwargs, waited.call_args.kwargs["timeout"]

    def test_a_walk_has_longer_than_any_other_program(self) -> None:
        order, waits = self.asked(lambda realm: realm.walk("-type", "s"))
        self.assertEqual(order["run"], ["find", "/", "-type", "s"])
        self.assertEqual(order["within"], gate.WALK_S)
        self.assertGreater(gate.WALK_S, 2 * egress_probe.RUN_S)
        self.assertGreater(waits, gate.WALK_S)
        self.assertIn("took 95.0 s", self.said.getvalue())

    def test_any_other_program_has_the_default(self) -> None:
        order, waits = self.asked(lambda realm: realm.in_realm("ss", "-tlnH"))
        self.assertEqual(order["within"], egress_probe.RUN_S)
        self.assertGreater(waits, egress_probe.RUN_S)


if __name__ == "__main__":
    unittest.main()
