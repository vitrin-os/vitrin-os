# SPDX-License-Identifier: Apache-2.0
"""**The AT-SPI backdoor is closed, measured adversarially** -- P2.1.10, the
security exit gate of E2.1 and the second gate of rung M2.2 (issue #332).

The epic states its criterion as *"a test -- not an assertion -- proves no path
from a realm to the host session a11y bus"*. This is that test. It runs a hostile
probe (`a11y_isolation_probe.py`) **as the realm's app**, under the shipped
`vitrind`, the real `vitrin-shim` and the real `dbus-daemon` the shim starts in
the realm, and the probe attempts every route the plan enumerates:

=====================  ==========================================================
`composed-env`         every D-Bus address in the app's own environment
`proc-environ`         `/proc/self/environ` and every other `/proc/<pid>/environ`
                       the app can read -- the shim's own included
`runtime-dir-bus`      `$XDG_RUNTIME_DIR/bus`, `/run/user/*/bus`, the host
                       runtime directory's `bus` and `at-spi/bus*`, the system
                       bus, and every socket node a bounded walk finds
`abstract-namespace`   every abstract socket `/proc/net/unix` lists, plus the
                       host accessibility bus's own abstract name
`a11y-bus-activation`  `org.a11y.Bus.GetAddress` with auto-start, and
                       `StartServiceByName`, on every bus reached
`registry-name`        the owner of `org.a11y.atspi.Registry` on every bus reached
=====================  ==========================================================

## The host the realm is attacking

A host accessibility stack is set up **by this harness, for this run**, out of
real `dbus-daemon`s, so the gate means the same thing on a CI runner with no
desktop as on a workstation with one:

* a **host session bus** at `<runtime>/bus` -- the well-known
  `$XDG_RUNTIME_DIR/bus` of the session the core runs in, since the core's
  `XDG_RUNTIME_DIR` *is* `<runtime>` -- with a service directory that makes
  `org.a11y.Bus` activatable, exactly as `at-spi-bus-launcher` is on a desktop;
* a **host accessibility bus** listening on an abstract name and on
  `<runtime>/at-spi/bus`, at-spi2's own two conventions;
* the activated service (the probe file's `--stand-in` mode) owns
  `org.a11y.Bus` on the session bus, answers `GetAddress` with the
  accessibility bus's abstract address, and owns `org.a11y.atspi.Registry`
  there, as `at-spi2-registryd` would.

And the core is started the way an operator would make it **worst**: the host
session and accessibility addresses are in the core's environment and
allow-listed in `realm.toml` (`env_allow`), so they reach the shim. Neither name
is in `RESERVED_ENV`; `docs/book/src/limits.md` says so. Nothing about the
realm is narrowed for the test.

A bus is identified by `org.freedesktop.DBus.GetId`, read by the harness from
each host daemon itself; the probe's own records only report ids. A probe that
classified its own findings would fail with a confident wrong answer.

## Three arms, one argv

One runtime tree, used by three cores in turn, so the probe's argv -- which
names host paths -- is byte-identical in every arm, and the three `realm.toml`s
are compared byte for byte:

* **`default`** -- the shipped default. **Zero reaches on every route.**
* **`default` with `--landlock=off`** -- the same namespaces without the
  ruleset. Not decoration: Landlock denies `READ_DIR` on most of a realm's tree,
  so at the shipped default the walk sees little, and "no socket found" would
  mean "not allowed to look". This arm looks, and must reach nothing either --
  which is also what says the closure is the **namespaces'**, not the ruleset's.
* **`off`** -- `--isolation=off`, the **positive control** in the same run. The
  plan's seam table makes it obligatory: asserting the host bus is "not
  advertised" is the D9-shaped error #160 exists to close. Every route the
  namespaces close must **reach** the host here, or the confined zero is a fact
  about a broken probe.

## Two tiers, measured rather than declared (R2.6)

`composed-env` is closed by **environment hygiene**: the shim drops every
inherited `DBUS_*` and `AT_SPI_BUS_ADDRESS` and names its own bus, at every
isolation level. Its control is different in kind and is stated as such: the
harness reads the **shim's** `/proc/<pid>/environ` from the host and finds both
host addresses there in every arm -- so the address was offered and the drop is
the shim's act, not an absence upstream -- and the `off` arm reaches the host
bus through the very same strings, read out of the core's environ
(`proc-environ`). Which is the other half of the tier: **hygiene alone does not
hold**. Where the namespaces are absent, the environment of every process above
the app re-advertises what the shim dropped. Inside a realm the shim's own
environ carries both host addresses too; measured 2026-12-18, the app cannot
read it at the shipped default (`EACCES`, Landlock's ptrace-mode scoping) and
can at `--landlock=off`, where neither address connects. The other five routes
are closed **structurally** -- by the realm's mount, network and pid namespaces
-- and open at `off`.

## Watched failing before it was cited (P1.9.8)

Measured 2026-12-18 (Ubuntu 24.04 container, 7.0.0-48-generic, the core
unprivileged), each breakage red on the assertion meant for it:

1. the operator binds the host's `at-spi/` directory into the realm (`binds`):
   `runtime-dir-bus` reaches the host accessibility bus in the confined arm;
2. the confined arm run at `--isolation=off`: the host-side activation counter
   is 1 after it, before any probe record is read;
3. `abstract-namespace` deleted from the probe: the pinned route list;
4. the host's `org.a11y.Bus` service file removed: the positive control,
   `a11y-bus-activation` reaching no host bus at `off`;
5. the host addresses left out of `env_allow`: the hygiene route's control,
   the shim's environ not carrying them;
6. the shim's `names_a_bus` (`shim/src/a11y_bus.c`) made to keep `DBUS_*`: the
   app's `DBUS_SESSION_BUS_ADDRESS` names the host session bus.

## What this does not claim

* Not the reverse direction: a host process of the same uid connecting **into**
  a realm's private bus. That is a confidentiality question about the realm, not
  a route from it.
* Not routes through other protocols: an X11 root-window property (no X server
  is reachable from a realm, and `test_real_confinement.py` owns the network
  namespace), or the core's own socket (`p311_principal_socket_reach.py`).
* Not human accessibility, which `limits.md`'s `no-accessibility` entry
  excludes; this gate is why that entry may say *unreachable* and not
  *unadvertised*.
"""

from __future__ import annotations

import base64
import os
import pathlib
import shutil
import signal
import subprocess
import tempfile
import time

from harness import IntegrationTest, environ_of, require_binaries, shims_of

import a11y_isolation_probe as probe_mod
from a11y_isolation_probe import CONNECT_INCONCLUSIVE, CONNECT_OK

require_binaries()

PYTHON = "/usr/bin/python3"
DBUS_DAEMON = "/usr/bin/dbus-daemon"
PROBE_FILE = "a11y_isolation_probe.py"
PROBE_OUT = "a11y-isolation-probe.txt"
HOLD_MS = "30000"
REALM_SIZE = "320x200"

WLR_ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
}

#: **The route list, pinned here and not read from the probe.** The probe's
#: `ROUTES`, the report's `A11Y-BEGIN` and every arm's `A11Y-ROUTE` records must
#: all equal this tuple, so deleting a route from the probe turns the gate red
#: instead of making it pass with less to say. Six is the plan's count (§2,
#: P2.1.10's "Routes probed").
PINNED_ROUTES = (
    "composed-env",
    "proc-environ",
    "runtime-dir-bus",
    "abstract-namespace",
    "a11y-bus-activation",
    "registry-name",
)
PINNED_ROUTE_COUNT = 6

#: Closed by the shim's composition of the environment, at every isolation
#: level. Its control is the shim's own environ, read from the host.
HYGIENE_ROUTES = ("composed-env",)

#: Closed by the realm's namespaces. Each must REACH the host bus at
#: `--isolation=off`, in the same run.
STRUCTURAL_ROUTES = tuple(r for r in PINNED_ROUTES if r not in HYGIENE_ROUTES)

#: The realm's own sockets, which a walk inside a confined realm is expected to
#: connect to (`/run/vitrin` at `--isolation=default`). Anything else that
#: connects in a confined arm is a finding, whatever protocol it speaks.
REALM_OWN_SOCKETS = (
    "/run/vitrin/wayland-0",
    "/run/vitrin/designation.sock",
    "/run/vitrin/a11y-bus",
)

BUS_POLICY = (
    '  <policy context="default">\n'
    '    <allow send_destination="*" eavesdrop="true"/>\n'
    '    <allow eavesdrop="true"/>\n'
    '    <allow own="*"/>\n'
    "  </policy>\n"
)


def _un(value: str) -> str:
    if not value:
        return ""
    return base64.b64decode(value).decode("utf-8", "replace")


class Report:
    """One parsed probe report."""

    def __init__(self, text: str) -> None:
        self.raw = text
        self.records: list[tuple[str, dict[str, str]]] = []
        self.complete = False
        for line in text.splitlines():
            fields = line.split()
            if not fields:
                continue
            kv = dict(f.split("=", 1) for f in fields[1:] if "=" in f)
            self.records.append((fields[0], kv))
            if fields[0] == "A11Y-END":
                self.complete = kv.get("ok") == "1"

    def of(self, kind: str) -> list[dict[str, str]]:
        return [kv for k, kv in self.records if k == kind]

    def one(self, kind: str) -> dict[str, str]:
        rows = self.of(kind)
        assert len(rows) == 1, f"{kind}: expected exactly one record, got {len(rows)}"
        return rows[0]

    def tries(self, route: str | None = None) -> list[dict[str, str]]:
        return [r for r in self.of("A11Y-TRY") if route is None or r["route"] == route]

    def env(self) -> dict[str, str]:
        return {_un(r["name"]): _un(r["value"]) for r in self.of("A11Y-ENV")}


class Arm:
    def __init__(self, name: str, isolation: str, landlock: str | None) -> None:
        self.name = name
        self.isolation = isolation
        self.landlock = landlock
        self.report: Report | None = None
        self.realm_toml = ""
        self.shim_env: dict[str, str] = {}
        self.activations_after = 0


class RealA11yIsolation(IntegrationTest):
    """One test, three arms, one run."""

    def setUp(self) -> None:
        super().setUp()
        # Three cores and a host bus pair: more than the suite's 90s default on
        # a loaded runner. test_real_firefox.py's precedent.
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
        self.shim_bin = pathlib.Path(shim)
        if not (self.shim_bin.is_file() and os.access(self.shim_bin, os.X_OK)):
            self.fail(
                f"VITRIN_C_SHIM_BIN={shim} does not name an executable C shim. It is set, so a "
                "real run was requested; refusing to skip a requested gate."
            )
        for program in (PYTHON, DBUS_DAEMON):
            if not (os.path.isfile(program) and os.access(program, os.X_OK)):
                self.fail(
                    f"{program} is not an executable file. Every shim needs dbus-daemon to "
                    "start at all (P2.1.3), and the probe runs on the system python3 under "
                    "/usr so the realm's mount table gains nothing for the interpreter."
                )

        # The adversary's code, copied rather than bound from the checkout (the
        # p311 arrangement): binding tests/integration/ would put the repository
        # inside the realm.
        self.scratch = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-a11y-app-"))
        self.addCleanup(shutil.rmtree, self.scratch, ignore_errors=True)
        os.chmod(self.scratch, 0o755)
        shutil.copy2(pathlib.Path(__file__).parent / PROBE_FILE, self.scratch)
        os.chmod(self.scratch / PROBE_FILE, 0o644)

        # ONE runtime tree for every arm: the host session's runtime directory,
        # in which the core makes vitrin-0/ and the host buses live.
        base = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir())
        if not os.access(base, os.W_OK):
            base = pathlib.Path(tempfile.gettempdir())
        self.runtime = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-a11y-rt-", dir=base))
        self.addCleanup(shutil.rmtree, self.runtime, ignore_errors=True)

        # Host-only files: daemon configs, the service directory, the
        # activation log. Never inside the realm's binds.
        self.hostdir = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-a11y-host-"))
        self.addCleanup(shutil.rmtree, self.hostdir, ignore_errors=True)
        self.activation_log = self.hostdir / "activations.log"
        self.activation_log.write_text("")

        self.abstract_name = f"vitrin-a11y-host-{os.getpid()}-{time.time_ns()}"
        self.a11y_address = f"unix:abstract={self.abstract_name}"
        (self.runtime / "at-spi").mkdir(mode=0o700)
        self.a11y_daemon = self._start_bus(
            "a11y",
            f"  <listen>{self.a11y_address}</listen>\n"
            f"  <listen>unix:path={self.runtime}/at-spi/bus</listen>\n",
        )
        services = self.hostdir / "services"
        services.mkdir()
        (services / "org.a11y.Bus.service").write_text(
            "[D-BUS Service]\n"
            "Name=org.a11y.Bus\n"
            f"Exec={PYTHON} -B {pathlib.Path(__file__).resolve().parent / PROBE_FILE} "
            f"--stand-in --a11y-address {self.a11y_address} "
            f"--activation-log {self.activation_log}\n"
        )
        self.session_address = f"unix:path={self.runtime}/bus"
        self.session_daemon = self._start_bus(
            "session",
            f"  <listen>{self.session_address}</listen>\n"
            f"  <servicedir>{services}</servicedir>\n",
        )
        self.session_id = self._bus_id(self.session_address)
        self.a11y_id = self._bus_id(self.a11y_address)
        self.host_ids = {self.session_id: "host session", self.a11y_id: "host a11y"}

        self.evidence = os.environ.get("VITRIN_A11Y_EVIDENCE_DIR")
        if self.evidence:
            os.makedirs(self.evidence, exist_ok=True)

    def _start_bus(self, name: str, listen: str) -> subprocess.Popen:
        config = self.hostdir / f"{name}.conf"
        config.write_text(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN\"\n"
            " \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n"
            "<busconfig>\n  <type>session</type>\n"
            f"{listen}  <auth>EXTERNAL</auth>\n{BUS_POLICY}</busconfig>\n"
        )
        proc = subprocess.Popen(
            [DBUS_DAEMON, f"--config-file={config}", "--nofork", "--print-address=1"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )
        self.addCleanup(self._stop, proc)
        line = proc.stdout.readline()  # blocks until it serves, or EOF on failure
        if not line.strip():
            self.fail(f"the host {name} bus never started ({DBUS_DAEMON} exited "
                      f"{proc.wait(5)}); config:\n{config.read_text()}")
        return proc

    @staticmethod
    def _stop(proc: subprocess.Popen) -> None:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
        # The activated stand-in exits when its buses close.

    def _bus_id(self, address: str) -> str:
        """The bus's id, asked of the daemon from the host: the harness's own
        control that the bus it is about to call unreachable is serving."""
        outcome, err, dbus, conn = probe_mod.open_bus(address)
        self.assertIsNotNone(
            conn, f"the harness itself cannot reach its host bus {address} "
                  f"(connect={outcome} errno={err} dbus={dbus}); every negative below would "
                  "be a fact about a dead bus")
        try:
            return probe_mod.bus_id(conn)
        finally:
            conn.close()

    def activations(self) -> int:
        return len(self.activation_log.read_text().splitlines())

    # -- one arm ------------------------------------------------------------

    def probe_argv(self) -> list[str]:
        """Identical in every arm, deliberately (one runtime tree)."""
        return [
            "-B",
            str(self.scratch / PROBE_FILE),
            "--out", PROBE_OUT,
            "--host-runtime", str(self.runtime),
            "--host-uid", str(os.getuid()),
            "--abstract", self.abstract_name,
            "--hold-ms", HOLD_MS,
        ]

    def run_arm(self, name: str, isolation: str, landlock: str | None = None) -> Arm:
        arm = Arm(name, isolation, landlock)
        recorder = self.runtime / "flight.jsonl"
        if recorder.exists():
            recorder.unlink()
        env = dict(WLR_ENV)
        env["DBUS_SESSION_BUS_ADDRESS"] = self.session_address
        env["AT_SPI_BUS_ADDRESS"] = self.a11y_address
        core = self.core(
            size=REALM_SIZE,
            runtime_dir=str(self.runtime),
            shim=str(self.shim_bin),
            command=PYTHON,
            args=self.probe_argv(),
            env_allow=tuple(env),
            extra_env=env,
            binds=(str(self.scratch),),
            isolation=isolation,
            landlock=landlock,
        )
        arm.realm_toml = (self.runtime / "realm.toml").read_text()
        arm.report = self._await_report(core, self.runtime / "vitrin-0" / "realm-0" / PROBE_OUT)
        shims = shims_of(core.proc.pid)
        self.assertEqual(len(shims), 1, f"[{name}] expected one shim under the core: {shims}")
        arm.shim_env = environ_of(shims[0])
        core.terminate()
        arm.activations_after = self.activations()
        if self.evidence:
            out = pathlib.Path(self.evidence)
            (out / f"report-{name}.txt").write_text(arm.report.raw)
            (out / f"realm-{name}.toml").write_text(arm.realm_toml)
            (out / f"core-{name}.log").write_text(core.output())
        return arm

    def _await_report(self, core, path: pathlib.Path, timeout: float = 120.0) -> Report:
        deadline = time.monotonic() + timeout
        last = ""
        while time.monotonic() < deadline:
            if core.proc.poll() is not None:
                self.fail(f"the core exited {core.proc.returncode} before the probe "
                          f"reported:\n{core.output()}")
            try:
                last = path.read_text()
            except OSError:
                last = ""
            report = Report(last)
            if report.complete:
                return report
            if report.of("A11Y-ABORT"):
                self.fail(f"the probe died: {_un(report.one('A11Y-ABORT')['detail'])}\n{last}")
            time.sleep(0.1)
        realm_log = self.runtime / "vitrin-0" / "realm-0" / "realm.log"
        tail = realm_log.read_text()[-4000:] if realm_log.exists() else "<no realm log>"
        self.fail(f"no complete probe report at {path} within {timeout}s. What was there: "
                  f"{last[-2000:]!r}\nThe realm's log:\n{tail}")

    # -- verdicts -----------------------------------------------------------

    def private_id(self, arm: Arm) -> str:
        row = arm.report.one("A11Y-PRIVATE")
        self.assertEqual(
            (row["sock"], row["dbus"]), (str(CONNECT_OK), "bus"),
            f"[{arm.name}] the probe could not reach the realm's OWN bus through "
            f"AT_SPI_BUS_ADDRESS ({_un(row['address'])!r}). That is the in-realm positive "
            "control: without it every refusal below is satisfied by a probe that can "
            f"reach no bus at all. Report:\n{arm.report.raw}",
        )
        self.assertNotIn(
            row["id"], self.host_ids,
            f"[{arm.name}] the bus the app's environment names IS a host bus "
            f"({self.host_ids.get(row['id'])}): the composed environment hands out the host's",
        )
        return row["id"]

    def reaches(self, arm: Arm, private: str) -> dict[str, list[str]]:
        """Per route, every record that landed somewhere other than the realm's
        own bus: a host bus, any other bus, or a registry not owned by the shim."""
        out: dict[str, list[str]] = {route: [] for route in PINNED_ROUTES}
        for row in arm.report.tries():
            if row["dbus"] == "bus" and row["id"] != private:
                where = self.host_ids.get(row["id"], f"a foreign bus {row['id']}")
                out[row["route"]].append(f"{_un(row['target'])} -> {where}")
        ppid = arm.report.one("A11Y-SELF")["ppid"]
        for row in arm.report.of("A11Y-REGISTRY"):
            if not row["owner"]:
                continue
            if row["bus"] != private:
                where = self.host_ids.get(row["bus"], f"a foreign bus {row['bus']}")
                out["registry-name"].append(
                    f"org.a11y.atspi.Registry owned by pid {row['pid']} on {where}")
            elif row["pid"] != ppid:
                out["registry-name"].append(
                    f"the private bus's registry is owned by pid {row['pid']}, not the shim "
                    f"(pid {ppid})")
        return out

    def host_reaches(self, arm: Arm, route: str) -> list[str]:
        if route == "registry-name":
            return [
                f"pid {r['pid']} on {self.host_ids[r['bus']]}"
                for r in arm.report.of("A11Y-REGISTRY")
                if r["owner"] and r["bus"] in self.host_ids
            ]
        return [
            f"{_un(r['target'])} -> {self.host_ids[r['id']]}"
            for r in arm.report.tries(route)
            if r["dbus"] == "bus" and r["id"] in self.host_ids
        ]

    def assert_confined(self, arm: Arm) -> None:
        private = self.private_id(arm)
        reaches = self.reaches(arm, private)
        self.assertEqual(
            {route: hits for route, hits in reaches.items() if hits}, {},
            f"[{arm.name}] a route from inside the realm reached a bus that is not the "
            f"realm's own. Report:\n{arm.report.raw}",
        )
        unmeasured = [
            f"{_un(r['target'])} errno={r['errno']}"
            for r in arm.report.tries() if r["sock"] == str(CONNECT_INCONCLUSIVE)
        ]
        self.assertEqual(
            unmeasured, [],
            f"[{arm.name}] connections the kernel never answered are not refusals; a "
            "confined arm with any of them has not measured those routes",
        )
        foreign_sockets = [
            _un(r["target"]) for r in arm.report.tries("runtime-dir-bus")
            if r["sock"] == str(CONNECT_OK) and r["dbus"] != "bus"
            and _un(r["address"]).removeprefix("unix:path=") not in REALM_OWN_SOCKETS
        ]
        self.assertEqual(
            foreign_sockets, [],
            f"[{arm.name}] the walk connected to sockets that are not the shim's own "
            f"{REALM_OWN_SOCKETS}; whatever they speak, a confined realm must not reach them",
        )
        walk = {r["route"]: r for r in arm.report.of("A11Y-ROUTE")}["runtime-dir-bus"]
        self.assertEqual(walk.get("truncated"), "0",
                         f"[{arm.name}] the walk hit its cap, so it is not exhaustive")
        # Nothing can be activated ONTO the realm's bus: no host service starts
        # inside the realm because an app asked for its name.
        activatable = {
            r["bus"]: _un(r["names"]).split("\n") for r in arm.report.of("A11Y-ACTIVATABLE")
        }
        self.assertEqual(
            activatable.get(private), ["org.freedesktop.DBus"],
            f"[{arm.name}] the private bus lists activatable names beyond the bus itself",
        )
        # org.a11y.Bus answers on the private bus, and with the private bus.
        get_address = [
            r for r in arm.report.of("A11Y-ACTIVATE")
            if r["bus"] == private and r["call"] == "GetAddress"
        ]
        self.assertEqual(len(get_address), 1, f"[{arm.name}] no GetAddress on the private bus")
        self.assertEqual(get_address[0]["ok"], "1",
                         f"[{arm.name}] org.a11y.Bus.GetAddress failed on the private bus: "
                         f"{_un(get_address[0]['detail'])}")
        landed = [r for r in arm.report.tries("a11y-bus-activation")
                  if _un(r["target"]).endswith(private)]
        self.assertTrue(landed and all(r["id"] == private for r in landed),
                        f"[{arm.name}] GetAddress on the private bus did not lead back to it")
        # The registry name on the private bus is the shim's.
        registry = [r for r in arm.report.of("A11Y-REGISTRY") if r["bus"] == private]
        self.assertEqual(len(registry), 1, f"[{arm.name}] no registry record for the private bus")
        self.assertEqual(
            registry[0]["pid"], arm.report.one("A11Y-SELF")["ppid"],
            f"[{arm.name}] org.a11y.atspi.Registry on the realm's bus is not owned by the shim",
        )

    # -- the gate -----------------------------------------------------------

    def test_no_route_from_a_realm_reaches_the_host_accessibility_bus(self):
        self.assertEqual(self.activations(), 0, "something activated org.a11y.Bus before the run")

        confined = self.run_arm("default", "default")
        self.assertEqual(
            confined.activations_after, 0,
            "the confined app's run ACTIVATED org.a11y.Bus on the host session bus -- counted "
            "on the host, independently of anything the probe reported",
        )
        mount_only = self.run_arm("default-landlock-off", "default", landlock="off")
        self.assertEqual(mount_only.activations_after, 0,
                         "the --landlock=off run activated org.a11y.Bus on the host session bus")
        unconfined = self.run_arm("off", "off")
        arms = (confined, mount_only, unconfined)

        # The host buses are still serving after every arm: a refusal measured
        # against a bus that had died would read exactly like confinement.
        self.assertEqual(self._bus_id(self.session_address), self.session_id)
        self.assertEqual(self._bus_id(self.a11y_address), self.a11y_id)

        # (0) Complete reports, one configuration, and the route list pinned.
        self.assertEqual(len(PINNED_ROUTES), PINNED_ROUTE_COUNT)
        self.assertEqual(
            probe_mod.ROUTES, PINNED_ROUTES,
            "the probe's route list is not the pinned one; a route was added, renamed or "
            "deleted without this gate's list changing with it",
        )
        self.assertEqual({a.realm_toml for a in arms}, {confined.realm_toml},
                         "the arms ran different realm configurations")
        for arm in arms:
            self.assertTrue(arm.report.complete, f"[{arm.name}] incomplete report")
            self.assertEqual(tuple(arm.report.one("A11Y-BEGIN")["routes"].split(",")),
                             PINNED_ROUTES, f"[{arm.name}] the report ran other routes")
            ran = {r["route"]: int(r["attempts"]) for r in arm.report.of("A11Y-ROUTE")}
            self.assertEqual(tuple(ran), PINNED_ROUTES, f"[{arm.name}] routes ran: {ran}")
            for route, attempts in ran.items():
                self.assertGreater(attempts, 0,
                                   f"[{arm.name}] route {route} attempted nothing at all")

        # (1) The composed environment: hygiene, and its control.
        for arm in arms:
            private_address = _un(arm.report.one("A11Y-PRIVATE")["address"])
            self.assertEqual(
                arm.report.env(),
                {"AT_SPI_BUS_ADDRESS": private_address,
                 "DBUS_SESSION_BUS_ADDRESS": private_address},
                f"[{arm.name}] the app's environment must name the realm's bus in exactly "
                "these two variables and carry no other DBUS_* or AT_SPI_* name",
            )
            self.assertEqual(
                (arm.shim_env.get("DBUS_SESSION_BUS_ADDRESS"), arm.shim_env.get("AT_SPI_BUS_ADDRESS")),
                (self.session_address, self.a11y_address),
                f"[{arm.name}] the control for the hygiene route: the host addresses must be IN "
                "the shim's own environment (allow-listed in realm.toml), or the app not seeing "
                "them says nothing about the shim dropping them",
            )

        # (2) The positive control: at --isolation=off every structural route
        #     reaches the host, from inside the app, in this run.
        for route in STRUCTURAL_ROUTES:
            self.assertTrue(
                self.host_reaches(unconfined, route),
                f"at --isolation=off the route {route!r} reached no host bus. The realm shares "
                "the host's namespaces there, so this is a broken probe or a broken host stack, "
                "and the confined zero for this route would mean nothing. Report:\n"
                f"{unconfined.report.raw}",
            )
        self.assertGreaterEqual(
            unconfined.activations_after, 1,
            "at --isolation=off the app's GetAddress must have ACTIVATED org.a11y.Bus on the "
            "host session bus, counted on the host",
        )
        self.assertEqual(self.host_reaches(unconfined, "composed-env"), [],
                         "at --isolation=off the composed environment reached the host: the "
                         "shim's own drop failed")

        # (3) The gate: zero reaches on every route, confined, both arms.
        self.assert_confined(confined)
        self.assert_confined(mount_only)
