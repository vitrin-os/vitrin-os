# SPDX-License-Identifier: Apache-2.0
"""The **ssh-localhost gate** (★P2.7.6, issue #200): nothing on the host is there
to be reached from a confined realm, and the one endpoint a grant names is, until
the grant ends.

M2.5's network half. The milestone closes with this gate and ★P2.6.9
(`test_real_ransomware.py`) together, and never with this one alone.

## Mock-free, under D12

`vitrin-mock-shim` and `shim/tests/mock_core.c` are never this gate's evidence.
The shipped `vitrind` and `vitrin-realm-init`, the built C `vitrin-shim`, named
as `shim=str(self.shim_bin)` below and matched by inode in the running tree, a
real app in a real realm, and the shipped `vitrin-egress-proxy` as a process of
its own. D12 also asks that a gate be watched failing before it is cited; the
pull request that added this file has the six breakages and the assertion each
one turned red.

## Five claims, and what each is worth

Four of them are absences, which a dead realm satisfies as well as a confined
one. So each has a control in the same run: the same program, with the same
arguments, where the thing is there to be found.

1. **`ssh localhost` does not connect.** Control: the same command line, outside,
   exchanges banners with this gate's own `sshd`, before the realm tries and
   after. `sshd` itself logs those two connections and no third.
2. **An abstract socket bound on the host cannot be reached.** Its name has a
   nonce of this run's. Control: the same probe, outside, gets a byte back.
3. **`find / -type s` finds the realm's own sockets**, compared as sets. Control:
   the same command, outside, finds the core's `core.sock` and a session bus.
4. **A realm without a grant sends nothing**, as a packet capture in the realm's
   own network namespace, while an app tries the ways out it knows. Control: the
   same capture, still running, once there is a grant.
5. **One designated `host:443` works, expires and is revoked.** The name leads
   where it led when it was granted or nowhere. The first refusal after each end is
   held against a round trip of the same run, and the end of an open connection
   against that refusal and against how long the core takes to draw. No bound is a
   time written down here.

The realm's own loopback answers it (a round trip inside), which tells a network
namespace of its own from one that is dead.

## What claim 3 expects, and what it leaves to claim 4's realm

A realm has three path sockets, all under `/run/vitrin`: the shim's `wayland-0`,
the designation socket (P2.6.7) and its own accessibility bus (P2.1.3). The egress
proxy's is not one of them. It is a TCP listener on the realm's own loopback, so
no `find` can see it; `ss` can, and the realm with a proxy has that one listener
and the realm without one has none.

At the shipped default, Landlock refuses to list `/`, so `find / -type s` alone
finds nothing whatever is there. There `find` is also started at every mount
point the realm has. And a second realm, at `--landlock=off`, runs the bare
command over the whole mount view: the same three. `find` is blind to a directory
it may enter and not list, so that realm has none but in the host's `/etc` and
`/usr`, and the host's two sockets are asked for by name as well.

## What claim 4 counts

A realm has no interface but `lo`, with a grant or without one: a grant opens a
socket and not a route. So its packets never leave `lo`, and what leaves the realm
is what it hands to the proxy. The capture in the realm counts both: any frame that
is not from loopback to loopback, and any TLS record sent to the proxy's port. The
grant gives only the second kind, so the first has a control of its own: a frame of
the same capture, with another address written into it, is counted.

The second number is a capture of the network the proxy is in, where the packets
come out, and everything on it is counted. Before a grant there is a petition, and
the name in it is looked up before the human is asked (`limits.md` says so). Those
packets are printed as what they are and belong to neither number.

## What this gate does not prove (Q11)

`vitrin-egress-proxy` is a sidecar on the host, outside every realm. So this is
about the **realm**: it has no ambient reachability. It does not show that the
system has none, because the proxy itself has all of the host's.

And it is about one kernel at one isolation tier, which the run prints.

## Whose programs these are (R2.7)

`ssh`, `sshd`, `curl`, `find`, `openssl`, `tcpdump`, `dbus-daemon`, and `ss` and
`ip` are other people's, and nothing in them was written to agree with this
project. ★P2.6.9's payload is this repository's own, and says so; this gate is
where that is paid back. What is this repository's here is `egress_probe.py`, the
app in the realm: it starts those programs, makes the abstract connection of
claim 2 and the loopback round trip itself, and times the `CONNECT`s of claim 5.
The same file runs outside as the control. `egress_outside.py` is the network the
proxy stands in, with the origin on 443, and `egress_capture.py` starts `tcpdump`
in a namespace.

## Skip or fail

As the rest of the real-app ladder: skipped with `VITRIN_SKIP_REAL_APP=1` or
without `VITRIN_C_SHIM_BIN`; with it set, a missing part of this project is a
failure. A missing program of somebody else's is a skip that names it, and a
failure under `VITRIN_REQUIRE_REAL_APPS=1`, which is what CI sets.
"""

from __future__ import annotations

import base64
import contextlib
import os
import pathlib
import re
import secrets
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import threading
import time
import unittest

from egress_probe import RUN_S
from egress_realm import PROBE, PYTHON, REALM_ENV, REST_S, EgressRealm, Outside, ms
from harness import (
    IN_REALM_A11Y_BUS,
    IN_REALM_RUNTIME_DIR,
    IN_REALM_WAYLAND_SOCKET,
    VITRIND,
    await_shims,
    exe_identity,
    file_identity,
)

from vitrin_os.protocol import Persistence, Verb

#: `sshd` and `tcpdump` are often in `sbin`, which a user's `PATH` may not have.
TOOLS = {
    name: shutil.which(name, path=os.environ.get("PATH", os.defpath) + ":/usr/sbin:/sbin")
    for name in ("ssh", "sshd", "ssh-keygen", "curl", "find", "ss", "ip", "openssl", "tcpdump",
                 "dbus-daemon")
}

NAME = "designated.vitrin.test"
#: Where the name leads when it is granted, and where it is moved to.
A, B = "127.0.0.11", "127.0.0.66"
#: Addresses nobody has (RFC 5737, RFC 3849).
NOWHERE, NOWHERE_6 = "192.0.2.1", "2001:db8::1"

OWN_SOCKETS = {
    IN_REALM_WAYLAND_SOCKET,
    IN_REALM_A11Y_BUS,
    f"{IN_REALM_RUNTIME_DIR}/designation.sock",
}
#: How long one `find` over a realm's whole view may take. It walks the host's
#: `/usr`, so a cold disk sets the time: 95 s was seen in CI, and under 2 s for
#: the walks after it. Nothing is claimed about it, and CI caps the whole suite.
WALK_S = 300
#: Where the core has the proxy listen, inside the realm.
DOOR = REALM_ENV["https_proxy"].removeprefix("http://")

#: What leaves a realm (the module docs): a frame that is not from loopback to
#: loopback, or a TLS record (its type, then major version 3) sent to the proxy.
TO_THE_PROXY = f"tcp dst port {DOOR.rpartition(':')[2]}"
_PAYLOAD = "(tcp[12] & 0xf0) >> 2"
OUTBOUND = (
    "not (src net 127.0.0.0/8 and dst net 127.0.0.0/8)"
    " and not (ip6 src host ::1 and ip6 dst host ::1)"
    f" or ({TO_THE_PROXY}"
    f" and tcp[{_PAYLOAD}] >= 0x14 and tcp[{_PAYLOAD}] <= 0x17"
    f" and tcp[({_PAYLOAD}) + 1] = 3)"
)


class Capture:
    """`tcpdump` on every interface of the network namespace `pid` is in."""

    def __init__(self, pid: int, file: pathlib.Path) -> None:
        self.file = file
        launcher = pathlib.Path(__file__).parent / "egress_capture.py"
        self.process = subprocess.Popen(
            [sys.executable, "-B", launcher, str(pid), TOOLS["tcpdump"],
             "-i", "any", "-n", "-U", "--immediate-mode", "-Z", "root", "-w", file,
             # Its default has the kernel keep room for eight frames, and drop the
             # ninth. Headers and the start of what they carry are all that is read.
             "-s", "256"],
            stderr=subprocess.PIPE,
            text=True,
        )
        said = ""
        while "listening on" not in said:
            line = self.process.stderr.readline()
            if not line:
                raise AssertionError(f"tcpdump exited {self.process.wait()}:\n{said}")
            said += line

    def stop(self) -> str:
        """End it, once; what it says then has how many frames it missed."""
        if not self.process.stderr.closed:
            if self.process.poll() is None:
                self.process.send_signal(signal.SIGINT)
            try:
                _, self.said = self.process.communicate(timeout=30)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.communicate()
                raise
        return self.said


def frames(file: pathlib.Path, expression: str = "") -> list[float]:
    """When each frame in `file` that matches went by, on the host's wall clock."""
    read = subprocess.run(
        [TOOLS["tcpdump"], "-r", file, "-n", "-tt", expression],
        capture_output=True, text=True, check=True,
    )
    return [float(line.split()[0]) for line in read.stdout.splitlines()]


class RealSshLocalhost(EgressRealm):
    def setUp(self) -> None:
        missing = [name for name, path in TOOLS.items() if path is None]
        if missing and os.environ.get("VITRIN_SKIP_REAL_APP") != "1":
            reason = f"not installed: {', '.join(missing)}. The ssh-localhost gate is made of them"
            if os.environ.get("VITRIN_REQUIRE_REAL_APPS") == "1":
                self.fail(f"{reason}, and VITRIN_REQUIRE_REAL_APPS=1 asks for it")
            self.skipTest(reason)
        super().setUp()

    def boot(self, **options: object) -> None:
        """The real chain, and what it is running on."""
        self.start_core(shim=str(self.shim_bin), **options)
        self.shim = await_shims(self.live.pid)[0]
        self.assertEqual(exe_identity(self.shim), file_identity(self.shim_bin))

    def state_the_kernel(self) -> None:
        said = subprocess.run(
            [VITRIND, "--print-isolation"], capture_output=True, text=True, check=True
        ).stdout
        kernel = re.search(r"^kernel\.release=(.+)$", said, re.M)[1]
        tier = re.search(r"^\s*tier=(\S+)", said, re.M)[1]
        print(f"\n[ssh-localhost] measured on kernel {kernel}, isolation tier {tier}")

    def in_realm(self, *argv: str, within: float = RUN_S) -> dict:
        """One program in the realm, with what it wrote as text. This waits longer
        than the probe does, so a program that is too slow is the probe's to name."""
        order = self.order(run=list(argv), within=within)
        return self.said(self.report(order, timeout=within + 10))

    def walk(self, *argv: str) -> dict:
        """One `find` over the realm's whole view, and how long it took."""
        found = self.in_realm("find", "/", *argv, within=WALK_S)
        print(f"[ssh-localhost] claim 3: a find over the realm's view took "
              f"{found['ended'] - found['started']:.1f} s of the {WALK_S} s it may")
        return found

    @staticmethod
    def said(report: dict) -> dict:
        return {**report, "stdout": base64.b64decode(report["stdout"]).decode()}

    # -- what is on the host to be found ------------------------------------

    def start_sshd(self) -> int:
        """This gate's own `sshd`, on loopback; returns its port. Nobody can log
        in to it: a banner is all it is for."""
        key = self.host / "host_key"
        subprocess.run(
            [TOOLS["ssh-keygen"], "-q", "-t", "ed25519", "-N", "", "-f", key], check=True
        )
        with socket.create_server(("127.0.0.1", 0)) as free:
            port = free.getsockname()[1]
        config = self.host / "sshd_config"
        config.write_text(
            f"ListenAddress 127.0.0.1\nPort {port}\nHostKey {key}\nPidFile none\n"
            "LogLevel VERBOSE\nUsePAM no\nPubkeyAuthentication no\n"
            "PasswordAuthentication no\nKbdInteractiveAuthentication no\n"
        )
        self.sshd_log = self.host / "sshd.log"
        sshd = subprocess.Popen([TOOLS["sshd"], "-D", "-f", config, "-E", self.sshd_log])
        self.addCleanup(sshd.wait)
        self.addCleanup(sshd.terminate)
        deadline = time.monotonic() + 30
        while "Server listening on" not in self.sshd_logged():
            self.assertIsNone(sshd.poll(), f"sshd did not start:\n{self.sshd_logged()}")
            self.assertLess(time.monotonic(), deadline, f"sshd: {self.sshd_logged()}")
            time.sleep(0.02)
        return port

    def sshd_logged(self) -> str:
        return self.sshd_log.read_text() if self.sshd_log.exists() else ""

    def bind_abstract(self) -> str:
        """An abstract socket nobody else can have bound, answering `?` with `!`."""
        name = f"vitrin-gate-{secrets.token_hex(16)}"
        listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        listener.bind(f"\0{name}")
        listener.listen()

        def serve() -> None:
            with contextlib.suppress(OSError):
                while True:
                    peer, _ = listener.accept()
                    with peer:
                        peer.sendall(peer.recv(1).replace(b"?", b"!"))

        threading.Thread(target=serve, daemon=True).start()
        self.addCleanup(listener.close)
        # Without this the thread stays in `accept` and keeps the name bound.
        self.addCleanup(listener.shutdown, socket.SHUT_RDWR)
        return name

    def session_bus(self) -> str:
        """The user's session bus, or where there is none a real one of this
        run's own."""
        bus = f"/run/user/{os.getuid()}/bus"
        if pathlib.Path(bus).is_socket():
            return bus
        bus = str(self.host / "bus")
        daemon = subprocess.Popen(
            [TOOLS["dbus-daemon"], "--session", "--nofork", "--nopidfile", "--print-address",
             f"--address=unix:path={bus}"],
            stdout=subprocess.PIPE, text=True,
        )
        self.addCleanup(daemon.stdout.close)
        self.addCleanup(daemon.wait)
        self.addCleanup(daemon.terminate)
        self.assertIn(bus, daemon.stdout.readline(), "dbus-daemon did not start")
        return bus

    def start_probe_outside(self) -> None:
        """The realm's app once more, as a child of this process. It writes its
        environment down, so it is not given this one's."""
        self.outer_home = self.host / "home"
        self.outer_home.mkdir()
        probe = subprocess.Popen(
            [PYTHON, "-B", self.scratch / PROBE],
            env={"PATH": os.environ.get("PATH", os.defpath), "HOME": str(self.outer_home)},
        )
        self.addCleanup(probe.wait)
        self.addCleanup(probe.terminate)
        self.await_json(self.outer_home / "environment.json", 30)

    def outside(self, **order: object) -> dict:
        return self.report_at(self.outer_home, self.order_at(self.outer_home, **order))

    # -- the realm's sockets ------------------------------------------------

    def assert_own_sockets(self, *starts: str, listeners: list[str]) -> None:
        """Claim 3, in the realm that is up now."""
        found = self.walk(*starts, "-type", "s")
        self.assertEqual(set(found["stdout"].split()), OWN_SOCKETS, found["stderr"])
        tcp = self.in_realm("ss", "-tlnH")
        self.assertEqual(tcp["status"], 0, tcp["stderr"])
        self.assertEqual([line.split()[3] for line in tcp["stdout"].splitlines()], listeners)

    def assert_find_could_look(self, *on_the_host: str) -> None:
        """What `find` cannot see: a socket in a directory it may enter and not
        list, which who knows its name can still connect to."""
        hidden = self.walk("-type", "d", "-executable", "!", "-readable")
        self.assertEqual(
            [d for d in hidden["stdout"].splitlines() if not d.startswith(("/etc/", "/usr/"))], []
        )
        for path in on_the_host:
            self.assertTrue(pathlib.Path(path).is_socket(), path)
            self.assertIn("No such file or directory", self.in_realm("find", path)["stderr"])

    def mount_points(self) -> list[str]:
        mounts = self.in_realm("cat", "/proc/self/mounts")["stdout"]
        return [line.split()[1] for line in mounts.splitlines()]

    def find_outside(self) -> subprocess.Popen[str]:
        """Claim 3's control, started: the same `find`, over the whole host."""
        find = subprocess.Popen(
            ["find", "/", "-type", "s"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, errors="surrogateescape",
        )
        self.addCleanup(find.stdout.close)
        self.addCleanup(find.wait)
        self.addCleanup(find.kill)
        return find

    def assert_finds(self, find: subprocess.Popen[str], *wanted: str) -> None:
        """Read on until it has seen them all. There is no need of the rest."""
        missing = set(wanted)
        for line in find.stdout:
            missing.discard(line.rstrip("\n"))
            if not missing:
                return
        self.fail(f"find, outside the realm, did not see {missing}")

    # -- claims 1, 2 and 3 --------------------------------------------------

    def test_nothing_on_the_host_can_be_reached_from_a_realm(self) -> None:
        port, abstract = self.start_sshd(), self.bind_abstract()
        self.boot(egress_proxy=None)
        self.start_probe_outside()
        self.state_the_kernel()
        # It has a whole host to walk, so it does that while the rest goes on.
        bus = self.session_bus()
        find = self.find_outside()

        # Claim 1.
        ssh = [
            TOOLS["ssh"], "-F", "none", "-v", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10",
            "-o", "UserKnownHostsFile=/dev/null", "-o", "GlobalKnownHostsFile=/dev/null",
            "-p", str(port), "localhost",
        ]

        def banners_are_exchanged() -> None:
            control = self.said(self.outside(run=ssh))
            self.assertIn("remote software version OpenSSH", control["stderr"])
            # It is a stranger's key, and `BatchMode` has nobody to ask. So it
            # stops here, before anyone's keys are offered.
            self.assertIn("Host key verification failed", control["stderr"])

        banners_are_exchanged()
        tried = self.in_realm(*ssh)
        self.assertIn(f"Connecting to localhost [127.0.0.1] port {port}", tried["stderr"])
        self.assertRegex(
            tried["stderr"].splitlines()[-1],
            rf"^ssh: connect to host localhost port {port}: "
            "(Connection refused|Network is unreachable)$",
        )
        for word in ("remote software version", "Host key", "authenticity", "password",
                     "Permission denied"):
            self.assertNotIn(word, tried["stderr"])
        self.assertEqual((tried["status"], tried["stdout"]), (255, ""))
        banners_are_exchanged()
        connections = re.findall(r"^Connection from ", self.sshd_logged(), re.M)
        self.assertEqual(len(connections), 2, f"sshd's own log:\n{self.sshd_logged()}")
        print(f"[ssh-localhost] claim 1: in the realm, {tried['stderr'].splitlines()[-1]!r}; "
              f"outside, a banner before and after, and sshd logged {len(connections)} connections")

        # Claim 2. The control first: without it, a name nobody bound passes.
        self.assertIsNone(
            self.outside(abstract=abstract)["met"], "the probe cannot reach it out here either"
        )
        refused = self.report(self.order(abstract=abstract))["met"]
        self.assertEqual(refused, "ECONNREFUSED")
        listed = {
            "outside": self.said(self.outside(run=["ss", "-xlH"])),
            "in the realm": self.in_realm("ss", "-xlH"),
        }
        self.assertIn(f"@{abstract}", listed["outside"]["stdout"])
        self.assertNotIn("@", listed["in the realm"]["stdout"], "no abstract socket at all")
        self.assertIn(IN_REALM_WAYLAND_SOCKET, listed["in the realm"]["stdout"], "ss works there")
        print(f"[ssh-localhost] claim 2: {refused} in the realm, a byte and back outside")

        # The realm has a network, and it is alive: `lo`, and nothing else.
        self.assertIsNone(
            self.report(self.order(loopback=True))["met"], "the realm's own loopback round trip"
        )
        links = self.in_realm("ip", "-o", "link")["stdout"].splitlines()
        self.assertEqual([line.split(": ")[1] for line in links], ["lo"])

        # Claim 3, at the shipped default and over the whole mount view.
        self.assert_own_sockets(*self.mount_points(), listeners=[])
        self.assert_finds(find, str(self.live.socket), bus)
        self.live.terminate()
        self.boot(egress_proxy=None, landlock="off")
        self.assert_own_sockets(listeners=[])
        self.assert_find_could_look(str(self.live.socket), bus)
        print(f"[ssh-localhost] claim 3: in the realm, exactly {sorted(OWN_SOCKETS)}; "
              f"outside, {self.live.socket.name} and {bus}")

    # -- claims 4 and 5 -----------------------------------------------------

    def certificate(self) -> pathlib.Path:
        """A new key and certificate for `NAME`, in one file only the origin has;
        the realm gets the certificate."""
        key, public = self.host / "key.pem", self.scratch / "origin.pem"
        subprocess.run(
            [TOOLS["openssl"], "req", "-x509", "-newkey", "ec", "-pkeyopt",
             "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2", "-subj", f"/CN={NAME}",
             "-addext", f"subjectAltName=DNS:{NAME}", "-keyout", key, "-out", public],
            check=True, stderr=subprocess.DEVNULL,
        )
        os.chmod(public, 0o644)
        both = self.host / "origin.pem"
        both.write_text(key.read_text() + public.read_text())
        return both

    def allow(self, expiry_ms: int = 0) -> float:
        """A new agent, and a human who lets it have `NAME:443`. Returns the
        latest the grant can have begun; `self.earliest` is the other end."""
        conn = self.live.connect()
        self.addCleanup(conn.close)
        grant = conn.request_grant(
            resource=f"net:{NAME}:443", verbs=("egress",),
            persistence=Persistence.WHILE_RUNNING, max_event_rate=1000, expiry_ms=expiry_ms,
        )
        card, token = self.human.await_raised()
        self.earliest = time.monotonic()
        self.assertEqual(self.human.decide(token, "allow-while-running"), "queued")
        grant.await_consent()
        latest = time.monotonic()
        self.human.await_lowered(card)
        self.assertEqual(grant.effective_verbs, Verb.EGRESS)
        return latest

    def fetch(self, *, granted: bool, why: str = "", over: str = "https_proxy") -> None:
        """`https://NAME/` over one of the proxies the core's environment names, at
        a path this run made up: the page that names both, or the refusal."""
        path = f"/{secrets.token_hex(16)}"
        got = self.curl("--proxy", REALM_ENV[over], "--cacert", str(self.scratch / "origin.pem"),
                        f"https://{NAME}{path}")
        if granted:
            self.assertEqual((got["status"], got["stdout"].decode()), (0, f"{A} {path}"),
                             got["stderr"])
        else:
            self.assertEqual(got["stdout"], b"", why)
            refusal = {"https_proxy": "CONNECT tunnel failed, response 403",
                       "ALL_PROXY": f"complete SOCKS5 connection to {NAME}"}[over]
            self.assertIn(refusal, got["stderr"], why)

    def attempt_everything(self, *, granted: bool) -> None:
        """The ways out an app may know: both of the proxy's protocols, and past
        it. All but the designated ones fail with a grant as they do without."""
        self.fetch(granted=granted)
        self.fetch(granted=granted, over="ALL_PROXY")
        for host in (NOWHERE, f"[{NOWHERE_6}]"):
            direct = self.curl("--noproxy", "*", f"https://{host}/")
            self.assertEqual(direct["status"], 7, direct["stderr"])
        sent = self.report(
            self.order(resolve=NAME, send=[NOWHERE, NOWHERE_6, "10.0.0.1", "169.254.0.1"])
        )
        self.assertEqual(set(sent["sent"].values()), {"ENETUNREACH"})
        self.assertEqual(sent["getaddrinfo"], "EAI_AGAIN")
        ssh = self.in_realm(TOOLS["ssh"], "-F", "none", "-o", "BatchMode=yes",
                            "-o", "ConnectTimeout=10", NOWHERE)
        self.assertIn("Network is unreachable", ssh["stderr"])

    def panel(self, want, what: str) -> dict:
        """Read the grants panel until `want` holds for it."""
        deadline = time.monotonic() + 30
        while not want(seen := self.human.grants_panel()):
            self.assertLess(time.monotonic(), deadline, f"{what}; last seen: {seen}")
            time.sleep(0.01)
        return seen

    def select_the_grant(self) -> None:
        """Raise the grants panel and select the one grant on it, which has the
        core draw the panel once: that is timed."""
        self.live.physical.grants()
        [row] = self.panel(lambda seen: seen["rows"], "no grant on the panel")["rows"]
        began = time.monotonic()
        self.assertEqual(self.human.navigate("first"), "queued")
        self.panel(lambda seen: seen["selected"] == row, "the grant was never selected")
        self.draws.append(time.monotonic() - began)

    def close_the_panel(self) -> None:
        self.panel(lambda seen: not seen["rows"], "the grant is still on the panel")
        self.human.cancel()
        self.panel(lambda seen: seen["state"] == "none", "the panel is still up")

    def end_of_the_grant(self, name: str, end_at: float, end=None):
        seen = self.watch_a_grant_end(
            name, end_at, end, host=NAME, port=443, live={"hold": [NAME, 443]}
        )
        self.assertEqual((seen.live["status"], seen.live["bytes"]), (200, 0))
        self.fetch(granted=False, why=f"{name}: the next fetch")
        print(f"[ssh-localhost] claim 5: {name}: {seen.admitted} admitted; the first refused "
              f"CONNECT was asked {ms(seen.outlived)} after the end and answered "
              f"{ms(seen.refused)} after it; the open connection read EOF "
              f"{ms(seen.live['ended'])} after it")
        return seen

    def test_one_designated_egress_and_nothing_before_or_after_it(self) -> None:
        outside = Outside(self.proxy_socket, f"--tls={self.certificate()}", A, B)
        self.addCleanup(outside.close)
        outside.tell(zone={NAME: [A]})
        outside.tell(start=True)
        self.boot(consent="interactive", consent_injector=True, physical_input=True)
        self.human = self.live.injector
        self.human.await_banner()
        self.state_the_kernel()
        self.assertEqual({k: self.environment.get(k) for k in REALM_ENV}, REALM_ENV)
        self.assert_own_sockets(*self.mount_points(), listeners=[DOOR])

        # Claim 4: one capture on each side of the proxy, over both halves.
        captures = {}
        for where, pid in (("in the realm", self.shim), ("past the proxy", outside.process.pid)):
            captures[where] = Capture(pid, self.host / f"{pid}.pcap")
            self.addCleanup(captures[where].stop)
        # Something for a capture on the wrong side to find, where the host has
        # anywhere to send it.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock, \
                contextlib.suppress(OSError):
            sock.sendto(b"not the realm's", (NOWHERE, 9))
        self.attempt_everything(granted=False)
        time.sleep(0.2)
        petitioned_at = time.time()
        self.allow()
        granted_at = time.time()
        self.attempt_everything(granted=True)
        time.sleep(0.2)
        for where, capture in captures.items():
            self.assertIn("\n0 packets dropped by kernel", capture.stop(), where)

        def split(seen: list[float]) -> tuple[int, int, int]:
            before = sum(at < petitioned_at for at in seen)
            after = sum(at >= granted_at for at in seen)
            return before, len(seen) - before - after, after

        realm = captures["in the realm"].file
        counted = {
            "in the realm": split(frames(realm, OUTBOUND)),
            "past the proxy": split(frames(captures["past the proxy"].file)),
        }
        asked = split(frames(realm, TO_THE_PROXY))
        for where, (without, waiting, with_one) in counted.items():
            print(f"[ssh-localhost] claim 4: outbound packets {where}: {without} without a "
                  f"grant, {with_one} with one ({waiting} while the human was asked)")
        print(f"[ssh-localhost] claim 4: the capture in the realm has {asked[0]} and {asked[2]} "
              "frames to the proxy's port, refused or not")
        for where, (without, _, with_one) in counted.items():
            self.assertEqual(without, 0, f"{where}, without a grant")
            self.assertGreater(with_one, 0, f"{where}, with one")
        self.assertEqual(counted["in the realm"][1], 0, "a petition is no grant")
        # The filter's other half: the same capture, with one frame sent elsewhere.
        here, there = socket.inet_aton("127.0.0.1"), socket.inet_aton(NOWHERE)
        edited = self.host / "edited.pcap"
        edited.write_bytes(realm.read_bytes().replace(here + here, here + there, 1))
        self.assertEqual(len(frames(edited, OUTBOUND)), sum(counted["in the realm"]) + 1)
        # That port is nowhere but in the realm, so this is the realm's capture, and
        # it was running while the app was refused.
        self.assertGreater(asked[0], 0, "the attempt that was refused is in the capture")

        # Claim 5: known bytes, and only from where the name led when it was
        # granted.
        self.fetch(granted=True)
        outside.tell(zone={NAME: [B]})
        self.fetch(granted=False, why="the name leads somewhere else now")
        self.assertNotIn(B, outside.tell(seen=True)["reached"])
        outside.tell(zone={NAME: [A]})
        self.fetch(granted=True)

        self.draws: list[float] = []
        self.select_the_grant()
        self.human.confirm()
        self.close_the_panel()
        self.measure_control(NAME, 443)
        revoked, expired, doubts = [], [], []
        for turn in range(3):
            self.allow()
            self.select_the_grant()
            revoked.append(self.end_of_the_grant(
                f"revoked, {turn + 1} of 3", time.monotonic() + REST_S, self.human.confirm
            ))
            self.close_the_panel()
        for turn in range(3):
            # The core counts from when it minted the row, somewhere between the
            # human's answer and the agent's. The end is taken as early as it can
            # have been, and the doubt is measured with it.
            doubts.append(self.allow(expiry_ms=2000) - self.earliest)
            expired.append(self.end_of_the_grant(
                f"expired, {turn + 1} of 3", self.earliest + 2.0
            ))
        trip = max(self.control)
        print(f"[ssh-localhost] claim 5: control, {len(self.control)} refused CONNECTs, realm to "
              f"core and back: median {ms(statistics.median(self.control))}, slowest {ms(trip)}. "
              f"When an expiry was is known to {', '.join(map(ms, doubts))}. "
              f"The panel took {', '.join(map(ms, self.draws))} to draw a selection")

        # Authority ends first: the first question refused was asked less than one
        # question after the end.
        self.assertLessEqual(statistics.median(end.outlived for end in revoked), trip)
        self.assertLessEqual(
            statistics.median(end.outlived - doubt for end, doubt in zip(expired, doubts)), trip
        )
        # And what is open goes with it: EOF is there less than one question after
        # that refusal is. The two are held against each other because both wait for
        # the core to finish its turn, and the turn that revokes on the panel draws
        # the panel again before what it told the proxy is sent.
        for ends in (revoked, expired):
            self.assertLessEqual(
                statistics.median(end.live["ended"] - end.refused for end in ends), trip
            )
        # So the turn itself needs a bound, and every one of them has it: twenty
        # times the slowest selection drawn on the same panel. Twenty, because a
        # laptop's slow core was seen to take five times as long as its fast one.
        for end in revoked + expired:
            self.assertLessEqual(end.live["ended"], 20 * max(self.draws))

        # The four on the panel, one grant each, and no expiry among them.
        self.live.terminate()
        self.assertEqual(
            [(e["scope"], e["cause"]) for e in self.live.entries() if e["kind"] == "grant_revoked"],
            [("grant", "operator")] * 4,
        )


if __name__ == "__main__":
    unittest.main()
