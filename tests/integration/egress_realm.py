# SPDX-License-Identifier: Apache-2.0
"""What the egress gates share: the core with a proxy beside it, a realm whose
app is `egress_probe.py`, and an agent that asks for `egress`.

Not a test module. The gates that use it differ in where the proxy runs and in
what they ask; everything here is the same for all of them.
"""

from __future__ import annotations

import base64
import itertools
import json
import os
import pathlib
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable
from typing import NamedTuple

from harness import EGRESS_PROXY, IntegrationTest, require_binaries

require_binaries()

from vitrin_os.protocol import Persistence, Verb  # noqa: E402

PYTHON = "/usr/bin/python3"
CURL = "/usr/bin/curl"
PROBE = "egress_probe.py"

#: Connections a realm may ask for at once before the proxy spaces them out
#: (`ASKS_PER_SEC`), less a margin for what a gate runs beside them.
BURST = 40
#: How long the proxy takes to forgive a whole burst.
REST_S = 1.2

#: What the core says it puts in every proxied realm's environment.
REALM_ENV = {
    "http_proxy": "socks5h://127.0.0.1:1080",
    "https_proxy": "http://127.0.0.1:1080",
    "ALL_PROXY": "socks5h://127.0.0.1:1080",
}

WLR_ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
}


def ms(seconds: float) -> str:
    return f"{seconds * 1000:.2f} ms"


class Outside:
    """`egress_outside.py`, and what it is told."""

    def __init__(self, proxy_socket: pathlib.Path, *args: str) -> None:
        script = pathlib.Path(__file__).parent / "egress_outside.py"
        self.process = subprocess.Popen(
            [sys.executable, "-B", script, EGRESS_PROXY, proxy_socket, *args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        self.port = self._answer()["port"]

    def _answer(self) -> dict:
        line = self.process.stdout.readline()
        if not line:
            raise AssertionError(
                f"egress_outside.py exited {self.process.wait()}; its error is above. It needs "
                "an unprivileged user namespace that keeps its capabilities, as a realm does"
            )
        return json.loads(line)

    def tell(self, **order: object) -> dict:
        self.process.stdin.write(json.dumps(order) + "\n")
        self.process.stdin.flush()
        return self._answer()

    def close(self) -> None:
        self.process.stdin.close()
        self.process.wait(timeout=30)
        self.process.stdout.close()


class End(NamedTuple):
    """What the realm saw of one grant's end; the times count from it."""

    #: How many `CONNECT`s were admitted before the first refusal.
    admitted: int
    #: How many were asked in all.
    asked: int
    #: When the first refused one was asked: how long authority outlived its end.
    outlived: float
    #: When that one had its answer.
    refused: float
    #: The report of the connection that was open when the grant ended.
    live: dict


class EgressRealm(IntegrationTest):
    def setUp(self) -> None:
        super().setUp()
        signal.alarm(0)
        signal.alarm(240)
        if os.environ.get("VITRIN_SKIP_REAL_APP") == "1":
            self.skipTest("VITRIN_SKIP_REAL_APP=1 (shared real-app-ladder opt-out)")
        shim = os.environ.get("VITRIN_C_SHIM_BIN")
        if not shim:
            self.skipTest(
                "VITRIN_C_SHIM_BIN is unset: no built C shim to run the real chain against. "
                "Build it (meson setup shim/build shim && meson compile -C shim/build) and "
                "point the variable at shim/build/vitrin-shim. CI sets it."
            )
        for program in (shim, PYTHON, CURL, str(EGRESS_PROXY)):
            if not (os.path.isfile(program) and os.access(program, os.X_OK)):
                self.fail(f"{program} is not an executable file, and a real run was requested")
        self.shim_bin = pathlib.Path(shim)

        self.scratch = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-egress-app-"))
        self.addCleanup(shutil.rmtree, self.scratch, ignore_errors=True)
        os.chmod(self.scratch, 0o755)
        shutil.copy2(pathlib.Path(__file__).parent / PROBE, self.scratch)
        os.chmod(self.scratch / PROBE, 0o644)

        self.host = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-egress-host-"))
        self.addCleanup(shutil.rmtree, self.host, ignore_errors=True)
        self.proxy_socket = self.host / "egress.sock"
        self.orders = itertools.count(1)

    def start_core(self, **options: object) -> None:
        """The core, told where the proxy listens, and its realm's app."""
        self.live = self.core(**{
            "shim": str(self.shim_bin),
            "command": PYTHON,
            "args": ["-B", str(self.scratch / PROBE)],
            "env_allow": tuple(WLR_ENV),
            "extra_env": WLR_ENV,
            "binds": (str(self.scratch),),
            "log_file": str(self.host / "core.log"),
            "egress_proxy": self.proxy_socket,
            **options,
        })
        self.home = self.live.storage_dir()
        self.environment = self.await_json(self.home / "environment.json", 30)

    def await_json(self, path: pathlib.Path, timeout: float) -> dict:
        deadline = time.monotonic() + timeout
        while not path.exists():
            if self.live.proc.poll() is not None:
                self.fail(f"the core exited {self.live.proc.returncode}:\n{self.live.output()}")
            if time.monotonic() > deadline:
                self.fail(f"no {path.name} in {timeout} s. The realm's log:\n"
                          f"{self.live.realm_output()[-4000:]}")
            time.sleep(0.005)
        return json.loads(path.read_text())

    # -- the realm's app ----------------------------------------------------

    def order(self, **order: object) -> int:
        """Leave the app an order; returns its number."""
        return self.order_at(self.home, **order)

    def order_at(self, home: pathlib.Path, **order: object) -> int:
        """The same, for the probe whose `HOME` is `home`."""
        number = next(self.orders)
        scratch = home / f"new-{number}"
        scratch.write_text(json.dumps(order))
        scratch.rename(home / f"order-{number}.json")
        return number

    def report(self, number: int, timeout: float = 60) -> dict:
        return self.report_at(self.home, number, timeout)

    def report_at(self, home: pathlib.Path, number: int, timeout: float = 60) -> dict:
        report = self.await_json(home / f"report-{number}.json", timeout)
        self.assertNotIn("error", report)
        return report

    def curl(self, *args: str) -> dict:
        """`curl` in the realm, with nothing but what the core told the app."""
        report = self.report(self.order(run=[CURL, "-q", "-sS", "--max-time", "30", *args]))
        report["stdout"] = base64.b64decode(report["stdout"])
        return report

    def tunnels(self, host: str, port: int, count: int = 1) -> list[dict]:
        """`count` HTTP `CONNECT`s from the realm, and how each was answered."""
        return self.report(self.order(ask=[host, port], count=count))["answers"]

    # -- one grant's end ----------------------------------------------------

    def measure_control(self, host: str, port: int) -> None:
        """Time a burst of `CONNECT`s that no live grant covers: a question from
        the realm through the proxy to the core, and its answer."""
        time.sleep(REST_S)
        answers = self.tunnels(host, port, BURST)
        self.assertTrue(all(a["refused"] for a in answers), answers)
        self.control = [a["answered"] - a["asked"] for a in answers]
        self.lead = max(0.005, 10 * statistics.median(self.control))

    def watch_a_grant_end(
        self,
        name: str,
        end_at: float,
        end: Callable[[], object] | None,
        *,
        host: str,
        port: int,
        live: dict[str, object],
    ) -> End:
        """Have the realm ask for `host:port` over and over while a grant ends at
        `end_at`, by calling `end` if it needs it, and while the order `live`
        has a connection open. The refusals join the control.
        """
        held = self.order(**live)
        # Asking is under way well before the end, and goes flat out about ten
        # questions before it, with most of the proxy's burst still to come.
        asking = self.order(
            ask=[host, port],
            at=end_at - 0.5,
            flat_out=end_at - self.lead,
            count=400,
            after_refusal=10,
        )
        if end is not None:
            time.sleep(max(0.0, end_at - time.monotonic()))
            end_at = time.monotonic()
            end()
        answers = self.report(asking)["answers"]
        cut = self.report(held)

        admitted = list(itertools.takewhile(lambda a: not a["refused"], answers))
        refused = answers[len(admitted):]
        self.assertTrue(refused, f"{name}: still admitted after {len(answers)}")
        self.assertTrue(all(a["refused"] for a in refused), f"{name}: admitted again")
        self.control += [a["answered"] - a["asked"] for a in refused[1:]]
        self.assertGreater(len(admitted), 1, f"{name}: too few were admitted before the end")
        # The last one may have been cut between its admission and its 200.
        self.assertEqual({a["status"] for a in admitted[:-1]}, {200})
        self.assertGreater(cut["ended"], end_at, f"{name}: the open connection ended first")
        return End(
            admitted=len(admitted),
            asked=len(answers),
            outlived=max(0.0, refused[0]["asked"] - end_at),
            refused=refused[0]["answered"] - end_at,
            live={**cut, "ended": cut["ended"] - end_at},
        )

    # -- the agent ----------------------------------------------------------

    def grant(self, port: int, *, host: str = "127.0.0.1", rate: int = 1000, expiry_ms: int = 0):
        """A new agent holding `egress` over one endpoint of the realm."""
        return self.grant_over(f"net:{host}:{port}", rate=rate, expiry_ms=expiry_ms)

    def grant_over(self, resource: str, *, rate: int = 1000, expiry_ms: int = 0):
        """A new agent holding `egress` over `resource`."""
        conn = self.live.connect()
        self.addCleanup(conn.close)
        self.petitioned = time.monotonic()
        grant = conn.request_grant(
            resource=resource,
            verbs=("egress",),
            persistence=Persistence.WHILE_RUNNING,
            max_event_rate=rate,
            expiry_ms=expiry_ms,
        )
        grant.await_consent()
        self.assertEqual(grant.effective_verbs, Verb.EGRESS)
        return conn, grant
