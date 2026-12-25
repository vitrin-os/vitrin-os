# SPDX-License-Identifier: Apache-2.0
"""The **egress gate** (P2.7.3, issue #197): a confined realm reaches the one
endpoint a grant names, through the proxy, until the grant ends. And a template
of several endpoints is one prompt, never an answer (P2.7.5, issue #199).

Mock-free. The shipped `vitrind` and `vitrin-realm-init`, the built C
`vitrin-shim`, the shipped `vitrin-egress-proxy` started beside the core as an
operator starts it, real `curl` inside a real confined realm, and an HTTP
origin this file serves on a port the kernel chose. The one instrument is
SIGUSR1 for the dead-man chord (`test_real_deadman.py`), which is this core's
`revoke`.

A property gate, not a milestone gate: M2.5 is ★P2.6.9 with ★P2.7.6, and "no
grant, zero packets" as a packet capture is the latter's (#200).

## What is measured, and against what

A bound in milliseconds would be a number about the runner. So each run
measures its own control: how long one refused `CONNECT` takes from the realm
through the proxy to the core and back, before the first grant ends and right
after each one does. That contains the proxy's round trip to the core, plus the
app's own hop to the proxy. A grant ends while the realm is asking for one
connection after another, and the first `CONNECT` refused has to have been
*asked* no later than the slowest control took: authority outlives its end by
less than one question. The live half is a `curl` that is receiving a page one
byte at a time when the grant ends; the instant it stops is reported.

A grant ends here in each way one can: its holder leaves, its time runs out,
and the dead-man chord. The first two are repeated and judged by their median, so
one descheduled runner is not a verdict. The chord is once per session, because it
seals the grant table; its order is asserted from the journal as well, where no
connection admitted can follow the revocation.

## Skip or fail

As the rest of the real-app ladder: skipped with `VITRIN_SKIP_REAL_APP=1` or
without `VITRIN_C_SHIM_BIN`; with it set, anything missing is a failure.
"""

from __future__ import annotations

import base64
import http.server
import itertools
import json
import os
import pathlib
import shutil
import signal
import socket
import statistics
import subprocess
import tempfile
import threading
import time
import unittest

from harness import (
    EGRESS_PROXY,
    IntegrationTest,
    await_shims,
    exe_identity,
    file_identity,
    require_binaries,
)

require_binaries()

from vitrin_os import errors  # noqa: E402
from vitrin_os.protocol import Persistence, Verb  # noqa: E402
from vitrin_os.wire import MessageDecoder, MessageEncoder  # noqa: E402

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

#: Connections a realm may ask for at once before the proxy spaces them out
#: (`ASKS_PER_SEC`), less a margin for the `curl` beside them.
BURST = 40
#: How long the proxy takes to forgive a whole burst.
REST_S = 1.2

#: `vitrin_grant.get_egress` and `vitrin_egress.request_connect`. The SDK has no
#: call for them, so this file writes the two frames.
OP_GET_EGRESS, OP_REQUEST_CONNECT = 4, 0
OP_CONNECTED = 0


class Origin(http.server.ThreadingHTTPServer):
    """An HTTP server on a loopback port the kernel chose."""

    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), Handler)
        self.page = os.urandom(65536)
        threading.Thread(target=self.serve_forever, daemon=True).start()

    @property
    def port(self) -> int:
        return self.server_address[1]

    def handle_error(self, *_args: object) -> None:
        """A client the core cut off is what this file is about."""


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        self.send_response(200)
        if self.path == "/page":
            self.send_header("Content-Length", str(len(self.server.page)))
            self.end_headers()
            self.wfile.write(self.server.page)
            return
        # `/drip`: a minute of page, a byte at a time.
        self.send_header("Content-Length", "6000")
        self.end_headers()
        for _ in range(6000):
            self.wfile.write(b".")
            time.sleep(0.01)

    def log_message(self, *_args: object) -> None:
        pass


def ancestors_of(pid: int) -> list[int]:
    found = []
    while pid > 1:
        status = pathlib.Path(f"/proc/{pid}/status").read_text()
        pid = int(status.split("\nPPid:", 1)[1].split(None, 1)[0])
        found.append(pid)
    return found


def network_of(pid: int | str) -> str:
    return os.readlink(f"/proc/{pid}/ns/net")


def ms(seconds: float) -> str:
    return f"{seconds * 1000:.2f} ms"


class RealEgress(IntegrationTest):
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
        self.origin = Origin()
        self.addCleanup(self.origin.shutdown)
        self.orders = itertools.count(1)
        self.connects = 0

    # -- the three processes ------------------------------------------------

    def start(self, **options: object) -> None:
        """The proxy, then the core: two children of this process."""
        socket_path = self.host / "egress.sock"
        self.proxy = self.egress_proxy(socket_path)
        self.live = self.core(
            shim=str(self.shim_bin),
            command=PYTHON,
            args=["-B", str(self.scratch / PROBE)],
            env_allow=tuple(WLR_ENV),
            extra_env=WLR_ENV,
            binds=(str(self.scratch),),
            log_file=str(self.host / "core.log"),
            egress_proxy=socket_path,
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

    def ask(self, port: int, count: int = 1) -> list[dict]:
        answers = self.report(self.order(ask=["127.0.0.1", port], count=count))["answers"]
        self.connects += len(answers)
        return answers

    # -- the agent ----------------------------------------------------------

    def grant(self, port: int, *, host: str = "127.0.0.1", rate: int = 1000, expiry_ms: int = 0):
        """A new agent holding `egress` over one endpoint of the realm."""
        conn = self.live.connect()
        self.addCleanup(conn.close)
        self.petitioned = time.monotonic()
        grant = conn.request_grant(
            resource=f"net:{host}:{port}",
            verbs=("egress",),
            persistence=Persistence.WHILE_RUNNING,
            max_event_rate=rate,
            expiry_ms=expiry_ms,
        )
        grant.await_consent()
        self.assertEqual(grant.effective_verbs, Verb.EGRESS)
        return conn, grant

    def agent_connects(self, conn, grant, port: int) -> socket.socket:
        """`request_connect` over the wire, and the socket it hands back."""
        facet = conn._allocate_id()
        send = conn._transport.send_frame
        send(MessageEncoder().put_new_id(facet).finish(grant.id, OP_GET_EGRESS))
        ask = MessageEncoder().put_string("127.0.0.1", max_bytes=253).put_uint(port)
        send(ask.finish(facet, OP_REQUEST_CONNECT))
        oid, opcode, payload, fd = conn._transport.recv_frame()
        self.assertEqual((oid, opcode), (facet, OP_CONNECTED))
        echo = MessageDecoder(payload)
        self.assertEqual((echo.string(max_bytes=253), echo.uint()), ("127.0.0.1", port))
        sock = socket.socket(fileno=fd)
        self.addCleanup(sock.close)
        sock.settimeout(30)
        return sock

    # -- one grant's end ----------------------------------------------------

    def end_of_a_grant(self, name: str, end_at: float, end=None) -> float:
        """Watch a grant end at `end_at`, by calling `end` if it needs it.

        Returns how long after that instant the first `CONNECT` refused was
        asked. The refusals after it join the control.
        """
        port = self.origin.port
        live = self.order(run=[CURL, "-q", "-sSN", "--max-time", "60", f"http://127.0.0.1:{port}/drip"])
        # Asking is under way well before the end, and goes flat out about ten
        # questions before it, with most of the proxy's burst still to come.
        asking = self.order(
            ask=["127.0.0.1", port],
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
        self.connects += len(answers)
        cut = self.report(live)

        admitted = list(itertools.takewhile(lambda a: not a["refused"], answers))
        refused = answers[len(admitted):]
        self.assertTrue(refused, f"{name}: still admitted after {len(answers)}")
        self.assertTrue(all(a["refused"] for a in refused), f"{name}: admitted again")
        self.control += [a["answered"] - a["asked"] for a in refused[1:]]
        self.assertGreater(len(admitted), 1, f"{name}: too few were admitted before the end")
        # The last one may have been cut between its admission and its 200.
        self.assertEqual({a["status"] for a in admitted[:-1]}, {200})
        # 18: the transfer closed early. 56: the connection was reset.
        self.assertIn(cut["status"], (18, 56), cut["stderr"])
        dripped = len(base64.b64decode(cut["stdout"]))
        self.assertTrue(0 < dripped < 6000, f"{name}: the live transfer had {dripped} bytes")
        self.assertGreater(cut["ended"], end_at, f"{name}: the live transfer ended first")

        outlived = max(0.0, refused[0]["asked"] - end_at)
        print(
            f"[real-egress] {name}: {len(admitted)} admitted; the first refused CONNECT was asked "
            f"{ms(outlived)} after the end and answered {ms(refused[0]['answered'] - end_at)} "
            f"after it; the live curl stopped {ms(cut['ended'] - end_at)} after it"
        )
        return outlived

    # -- the gate -----------------------------------------------------------

    def test_a_realm_reaches_its_granted_endpoint_until_the_grant_ends(self) -> None:
        self.start()
        port, page = self.origin.port, self.origin.page
        url = f"http://127.0.0.1:{port}/page"

        # The proxy is this process's child and nobody else's, on the host's
        # network. The realm is the core's descendant, on its own.
        shim = await_shims(self.live.pid)[0]
        self.assertEqual(exe_identity(shim), file_identity(self.shim_bin))
        self.assertIn(self.live.pid, ancestors_of(shim))
        self.assertNotIn(self.live.pid, ancestors_of(self.proxy.pid))
        self.assertEqual(ancestors_of(self.proxy.pid)[0], os.getpid())
        self.assertEqual(network_of(self.proxy.pid), network_of("self"))
        self.assertNotEqual(network_of(shim), network_of("self"))
        told = {name: self.environment.get(name) for name in REALM_ENV}
        self.assertEqual(told, REALM_ENV)

        # No grant: refused, on both of the proxy's protocols. And there is no
        # way around it, to an origin that is up and serving.
        tunnel = ("--proxytunnel", "--proxy", REALM_ENV["https_proxy"], url)
        for args in ((url,), tunnel):
            refused = self.curl(*args)
            self.assertNotEqual(refused["status"], 0)
            self.assertEqual(refused["stdout"], b"")
        self.connects += 2
        self.assertEqual(self.curl("--noproxy", "*", url)["status"], 7, "connect must fail")
        host = subprocess.run([CURL, "-q", "-sS", url], capture_output=True, check=True)
        self.assertEqual(host.stdout, page)

        # The same two command lines under a grant.
        first, held = self.grant(port)
        for args in ((url,), tunnel):
            fetched = self.curl(*args)
            self.assertEqual((fetched["status"], fetched["stdout"]), (0, page), fetched["stderr"])
        self.connects += 2

        # It is that endpoint's: another port is not in it, nor the same one by
        # another name, until a grant names that.
        other = Origin()
        self.addCleanup(other.shutdown)
        self.assertEqual(self.ask(other.port)[0]["refused"], "not_granted")
        by_name = f"http://localhost:{port}/page"
        self.assertNotEqual(self.curl(by_name)["status"], 0)
        named, _ = self.grant(port, host="localhost")
        self.assertEqual(self.curl(by_name)["stdout"], page)
        self.connects += 2
        named.close()

        # The agent's own connection, through the same proxy.
        sock = self.agent_connects(first, held, port)
        sock.sendall(b"GET /page HTTP/1.0\r\n\r\n")
        body = b""
        while chunk := sock.recv(65536):
            body += chunk
        self.assertTrue(body.endswith(page))
        first.close()

        # The grant's own ceiling, with its hint.
        slow, _ = self.grant(other.port, rate=1)
        answers = self.ask(other.port, 2)
        self.assertEqual((answers[0]["status"], answers[1]["status"]), (200, 429))
        self.assertEqual(answers[1]["refused"], "rate_limited")
        self.assertGreater(answers[1]["retry_after_ms"], 0)
        slow.close()

        # The control: a whole question and its answer.
        time.sleep(REST_S)
        self.control = [a["answered"] - a["asked"] for a in self.ask(other.port, BURST)]
        self.lead = max(0.005, 10 * statistics.median(self.control))
        print()

        # The holder leaves.
        left = []
        for turn in range(5):
            holder, _ = self.grant(port)
            left.append(self.end_of_a_grant(
                f"the holder leaves, {turn + 1} of 5", time.monotonic() + REST_S, holder.close
            ))

        # Time runs out. The core counts from when it minted the row, which was
        # between the petition and its answer, so the end is taken as early as
        # it can have been and the doubt is measured with it.
        over = []
        for turn in range(3):
            self.grant(port, expiry_ms=2000)
            doubt = time.monotonic() - self.petitioned
            over.append(self.end_of_a_grant(
                f"the grant expires, {turn + 1} of 3", self.petitioned + 2.0
            ) - doubt)

        # The chord, with an agent's socket open as well.
        time.sleep(REST_S)
        last, held = self.grant(port)
        sock = self.agent_connects(last, held, port)
        self.end_of_a_grant(
            "the dead-man chord",
            time.monotonic() + REST_S,
            lambda: os.kill(self.live.pid, signal.SIGUSR1),
        )
        self.assertIsNone(self.live.proc.poll(), "the core must have been built with "
                          "dead-man-injector, which run.sh does")
        try:
            self.assertEqual(sock.recv(1), b"", "the agent's socket is closed too")
        except ConnectionResetError:
            pass
        self.assertEqual(self.ask(port)[0]["refused"], "revoked")
        self.assertIsNone(self.proxy.poll(), "the proxy outlives every grant")

        bound = max(self.control)
        print(f"[real-egress] control, {len(self.control)} refused CONNECTs, realm to core and "
              f"back: median {ms(statistics.median(self.control))}, slowest {ms(bound)}")
        self.assertLessEqual(statistics.median(left), bound, "the holder leaves")
        self.assertLessEqual(statistics.median(over), bound, "the grant expires")

        self.live.terminate()
        self.assert_journal()

    def test_a_template_is_one_prompt_and_a_deny_leaves_nothing_open(self) -> None:
        """A shortcut, not a pre-approval (P2.7.5): with a template configured
        and a human answering, the first petition is one prompt, and a Deny
        leaves every host it lists refused."""
        second, beside = Origin(), Origin()
        self.addCleanup(second.shutdown)
        self.addCleanup(beside.shutdown)
        listed = [self.origin, second]
        self.start(
            consent="interactive",
            consent_injector=True,
            egress_templates={"browsing": [f"127.0.0.1:{o.port}" for o in listed]},
        )
        human = self.live.injector
        human.await_banner()
        conn = self.live.connect()
        self.addCleanup(conn.close)

        def petition(button: str):
            grant = conn.request_grant(
                resource="egress_template:browsing",
                verbs=("egress",),
                persistence=Persistence.WHILE_RUNNING,
            )
            card, token = human.await_raised()
            self.assertEqual(human.decide(token, button), "queued")
            human.await_lowered(card)
            return grant

        def refused_everywhere() -> None:
            for origin in listed:
                self.assertEqual(self.ask(origin.port)[0]["refused"], "not_granted")
                url = f"http://127.0.0.1:{origin.port}/page"
                self.assertNotEqual(self.curl(url)["status"], 0)

        def prompts() -> tuple[int, int]:
            entries = self.live.entries()
            return (
                sum(e["kind"] == "petition_requested" for e in entries),
                sum(e["kind"] == "consent_transition" and e["state"] == "shown" for e in entries),
            )

        # The table alone opens nothing, and an app that is refused asks nobody.
        refused_everywhere()
        self.assertEqual(prompts(), (0, 0))

        with self.assertRaises(errors.GrantDenied):
            petition("deny").await_consent()
        self.assertEqual(prompts(), (1, 1))
        refused_everywhere()
        self.assertEqual(prompts(), (1, 1))

        # One more prompt, and all of the list is open: that and nothing else.
        petition("allow-while-running").await_consent()
        for origin in listed:
            fetched = self.curl(f"http://127.0.0.1:{origin.port}/page")
            self.assertEqual((fetched["status"], fetched["stdout"]), (0, origin.page))
        self.assertEqual(self.ask(beside.port)[0]["refused"], "not_granted")
        self.assertEqual(prompts(), (2, 2))

    def assert_journal(self) -> None:
        """Every connection is in the core's own record, with its grant."""
        entries = self.live.entries()
        self.assertEqual(sum(e["kind"] == "egress_proxy_attached" for e in entries), 1)
        uses = [e for e in entries if e["kind"] == "use_decision" and e["verb"] == "egress"]
        folded = sum(
            e["repeats"] for e in entries
            if e["kind"] == "use_refusal_summary" and e["verb"] == "egress"
        )
        apps = [e for e in uses if e["connect"]["asked_by"] == "realm"]
        live_curls = 5 + 3 + 1
        self.assertEqual(len(apps) + folded, self.connects + live_curls)
        self.assertTrue(all(e["connect"]["realm"] == "realm-0" for e in apps))
        self.assertEqual(sum(e["connect"]["asked_by"] == "principal" for e in uses), 2)
        for use in uses:
            if use["decision"] in ("allowed", "owed") or use["refusal"] != "not_granted":
                self.assertTrue(use["grant_id"], use)

        chord = next(e["seq"] for e in entries if e["kind"] == "dead_man_triggered")
        after = [e for e in uses if e["seq"] > chord]
        self.assertTrue(after)
        self.assertEqual({e["decision"] for e in after}, {"refused"})
        self.assertEqual({e["refusal"] for e in after}, {"revoked"})
        print(f"[real-egress] {len(apps) + folded} app connections journaled, "
              f"{sum(e['decision'] == 'allowed' for e in apps)} of them admitted")


if __name__ == "__main__":
    unittest.main()
