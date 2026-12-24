# SPDX-License-Identifier: Apache-2.0
"""What the egress gates share: the core with a proxy beside it, a realm whose
app is `egress_probe.py`, and an agent that asks for `egress`.

Not a test module. `test_real_egress.py` and `test_real_egress_pin.py` differ in
where the proxy runs and in what they ask; everything here is the same for both.
"""

from __future__ import annotations

import base64
import itertools
import json
import os
import pathlib
import shutil
import signal
import tempfile
import time

from harness import EGRESS_PROXY, IntegrationTest, require_binaries

require_binaries()

from vitrin_os.protocol import Persistence, Verb  # noqa: E402

PYTHON = "/usr/bin/python3"
CURL = "/usr/bin/curl"
PROBE = "egress_probe.py"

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
        self.live = self.core(
            shim=str(self.shim_bin),
            command=PYTHON,
            args=["-B", str(self.scratch / PROBE)],
            env_allow=tuple(WLR_ENV),
            extra_env=WLR_ENV,
            binds=(str(self.scratch),),
            log_file=str(self.host / "core.log"),
            egress_proxy=self.proxy_socket,
            **options,
        )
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
        number = next(self.orders)
        scratch = self.home / f"new-{number}"
        scratch.write_text(json.dumps(order))
        scratch.rename(self.home / f"order-{number}.json")
        return number

    def report(self, number: int, timeout: float = 60) -> dict:
        report = self.await_json(self.home / f"report-{number}.json", timeout)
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
