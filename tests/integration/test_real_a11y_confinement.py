# SPDX-License-Identifier: Apache-2.0
"""Both confinement policies, measured beside a live accessibility stack
(P2.6.12, issue #336).

The seccomp deny-list (P2.6.4) and the Landlock ruleset (P2.6.3) were written
and gated against realms with accessibility switched off. This runs their
probes in a realm that has it: shipped `vitrind` -> shipped `vitrin-realm-init`
-> the built C shim with its private `dbus-daemon` -> the pinned Firefox ESR,
whose AT-SPI bridge feeds the shim's collector and whose GSettings loaded the
dconf backend. No mock on any seam. A PROPERTY gate, not a milestone gate.

**The stack is proved live, not assumed.** Before a probe runs, the harness
reads the environment of the shim, the app and Firefox from the host and finds
none of the variables that switch the bridge off; the addresses there name the
realm's own bus; the shim's ledger says `a11y-bridge: on`; the page's elements
are in the tree the SDK observes; and Firefox has the dconf backend mapped and
its shared file in the realm. After the probes the page scrolls and the tree
must follow, so the stack was up on both sides of them.

**The probes are the ones P2.6.4 and P2.6.3 are held by**, run by the realm's
app next to the browser (`a11y_confinement_app.py`):

* every row of `vitrind --print-seccomp` with its exact errno, through
  `test_real_seccomp.assert_every_row`. The positive control is the same probe
  client outside any realm, because it measures the kernel;
* the Landlock rungs a realm can observe: the paths no rule grants, writing,
  truncating and reparenting inside the granted trees, the runtime directory
  the app's own domain narrows, truncation in `/proc`, and device ioctls. The
  control is a second realm at `--landlock=off`, same `realm.toml`, same
  Firefox. Rung 6's scoping is not here: a realm's namespaces leave it nobody
  outside to signal or to reach by an abstract name. Rung 9's right to connect
  is only ever used where it is granted.

**What this gate cannot say is that nothing else was refused.** Firefox can be
denied a file and carry on. `landlock-denials.sh --control --check` over this
module answers that: it traces the first test here at both settings and fails
on any refusal without a ruling in `denials.py`.

Skips and fails on firefox_realm.py's terms.
"""

from __future__ import annotations

import errno
import json
import os
import pathlib
import platform
import shutil
import subprocess
import tempfile
import time
import tomllib
import unittest

from harness import (
    CORE_WRAPPER,
    IN_REALM_HOME,
    IN_REALM_RUNTIME_DIR,
    LANDLOCK_MIN_ABI,
    VITRIND,
    await_shims,
    descendant_named,
    environ_of,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

# The modules, not their classes: `unittest` collects every TestCase it finds
# in a module's namespace, and would run those gates a second time here.
import a11y_confinement_app as app  # noqa: E402
import test_real_confinement as confinement  # noqa: E402
import test_real_seccomp as seccomp  # noqa: E402
from firefox_realm import FIRST_TREE_S, PAGES, FirefoxRealm  # noqa: E402

PYTHON = "/usr/bin/python3"
APP_FILE = "a11y_confinement_app.py"
PROBE_OUT = "a11y-confinement-probe.txt"

#: The page scrolls itself every 3 s, so its tree changes with nobody acting.
PAGE = PAGES / "node-scroll.html"

#: What switches the bridge off, in the toolkit, in Firefox or in the shim, and
#: what would replace dconf. Pinned by the acceptance runs until P2.1.3.
PINS = (
    "GTK_A11Y",
    "NO_AT_BRIDGE",
    "GNOME_ACCESSIBILITY",
    "VITRIN_SHIM_A11Y",
    "GSETTINGS_BACKEND",
)

#: Directories the mount table makes and no rule grants.
SCAFFOLDING = ("/", "/run", "/vitrin")
#: Hierarchies `landlock::grants` names, so the refusals above are its choice.
GRANTED = ("/usr", "/etc", "/proc", IN_REALM_HOME, "/dev/null")

#: The realm's own trees, all of whose operations must work under both domains.
OWN_TREES = ("/tmp", IN_REALM_HOME, "/dev/shm")


class RealA11yConfinement(FirefoxRealm):
    #: Two Firefox realms and a third core in one test; a tracer
    #: (`landlock-denials.sh`) stops every process at every syscall.
    ALARM_S = 420
    FIRST_BANDS_S = 300.0 if CORE_WRAPPER else FIRST_TREE_S

    def setUp(self) -> None:
        super().setUp()
        client = seccomp._resolve_app(self.shim_bin)
        if client is None:
            self.fail(
                f"no {seccomp.APP_NAME} beside the C shim ({self.shim_bin.resolve().parent}). "
                "It is co-built with the shim; rebuild it, or set VITRIN_SOLID_APP."
            )
        self.client = str(pathlib.Path(client).resolve())
        self.scratch = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-a11y-app-"))
        self.addCleanup(shutil.rmtree, self.scratch, ignore_errors=True)
        self.scratch.chmod(0o755)
        shutil.copy2(pathlib.Path(__file__).parent / APP_FILE, self.scratch)
        (self.scratch / APP_FILE).chmod(0o644)

    def probe_argv(self) -> list[str]:
        argv = ["--syscall-probe", "--probe-out", PROBE_OUT]
        for path in (*SCAFFOLDING, *GRANTED):
            argv += ["--probe", path]
        # Connecting first: in the control run the operations after it replace
        # the shim's sockets.
        argv += ["--sockop", f"connect:{confinement.WAYLAND_SOCKET}"]
        for path in confinement.OWNED_SOCKETS:
            for op in ("rename", "unlink", "bind"):
                argv += ["--sockop", f"{op}:{path}"]
        return argv + ["--sockop", f"bind:{confinement.FRESH_SOCKET}"]

    def launch(self, url: str) -> tuple[str, list[str], tuple[str, ...]]:
        firefox = str(pathlib.Path(self.firefox_bin).resolve())
        args = ["-I", "-B", str(self.scratch / APP_FILE), firefox, url]
        binds = (
            str(self.scratch),
            str(pathlib.Path(firefox).parent),
            str(pathlib.Path(self.client).parent),
        )
        return PYTHON, [*args, "--", self.client, *self.probe_argv()], binds

    # -- the stack ----------------------------------------------------------

    def band(self, grant, deadline: float):
        """Where the page's lower band is: on screen at both ends of the scroll."""
        while True:
            node = self.observe(grant, deadline).tree.find("group", "Secret")
            if node and node.bounds:
                return node.bounds
            self.assertLess(
                time.monotonic(),
                deadline,
                "the page's elements never reached the SDK. They travel Firefox's AT-SPI "
                "bridge -> the realm's dbus-daemon -> the shim's collector, so one of those "
                "is not running, or a policy refuses it something",
            )
            time.sleep(0.2)

    def follows(self, grant) -> None:
        """The tree moves when the page does: the bridge is delivering now."""
        deadline = time.monotonic() + 60.0
        first = self.band(grant, deadline)
        while self.band(grant, deadline) == first:
            self.assertLess(
                time.monotonic(),
                deadline,
                f"the page scrolls every 3 s and its tree stayed at {first}: the "
                "accessibility stack stopped",
            )
            time.sleep(0.2)

    def live(self, core):
        """Prove the realm runs the stack with nothing pinning it off."""
        print(f"\n[a11y-confinement] spine: {' -> '.join(self.spine(core))}")
        shim = await_shims(core.pid, timeout=5.0)[0]
        pids = {
            "vitrin-shim": shim,
            "the realm's app": descendant_named(shim, "python3"),
            "firefox": descendant_named(shim, "firefox"),
        }
        for who, pid in pids.items():
            env = environ_of(pid)
            self.assertIn(
                "XDG_RUNTIME_DIR", env, f"cannot read the environment of {who} (pid {pid})"
            )
            self.assertEqual(
                sorted(set(env) & set(PINS)),
                [],
                f"{who} runs with accessibility or dconf pinned off, so this realm is the "
                "shape both policies were already measured in",
            )
        env = environ_of(pids["firefox"])
        for name in ("AT_SPI_BUS_ADDRESS", "DBUS_SESSION_BUS_ADDRESS"):
            self.assertTrue(
                env.get(name, "").startswith(f"unix:path={confinement.A11Y_BUS}"),
                f"Firefox's {name} is {env.get(name)!r}, not the realm's own bus",
            )
        config = core.realm.read_text()
        self.assertEqual([pin for pin in PINS if pin in config], [], config)
        # `landlock-denials.sh --check` reads this line: the parents of what a
        # realm binds are the directories no rule grants on purpose.
        binds = map(os.path.realpath, tomllib.loads(config)["realm"][0]["binds"])
        print(f"[a11y-confinement] binds: {':'.join(binds)}")

        grant = whole_realm_grant(core.connect())
        self.band(grant, time.monotonic() + self.FIRST_BANDS_S)
        self.assertIn("a11y-bridge: on", self.realm_log(core))

        maps = pathlib.Path(f"/proc/{pids['firefox']}/maps").read_text()
        self.assertIn(
            "libdconfsettings.so",
            maps,
            "Firefox did not load GSettings' dconf backend, so this run says nothing about "
            "what dconf needs. It comes with GTK (dconf-gsettings-backend on Debian and "
            "Ubuntu)",
        )
        self.assertTrue(
            (core.realm_dir() / "dconf" / "user").is_file(),
            f"dconf is loaded and its shared file {IN_REALM_RUNTIME_DIR}/dconf/user does not "
            "exist: the realm refused to let it be created, and dconf carries on without it",
        )
        print(
            f"[a11y-confinement] live on {platform.release()}: none of {', '.join(PINS)} set "
            f"in {', '.join(pids)}; a11y-bridge on; page elements observed; dconf mapped"
        )
        return grant

    def realm_log(self, core) -> str:
        # Not `realm_output`, which caches its first read.
        return core.realm_log_path().read_text(errors="replace")

    def test_the_stack_is_live_with_nothing_pinned_off(self) -> None:
        """Also the workload `landlock-denials.sh` traces, so it probes nothing."""
        core = self.boot(PAGE)
        self.follows(self.live(core))
        (core.realm_dir() / app.LAST).touch(exist_ok=False)
        deadline = time.monotonic() + 60.0
        while not (core.realm_dir() / app.SEEN).exists():
            self.assertLess(
                time.monotonic(), deadline, "the realm's app never made its last refused call"
            )
            time.sleep(0.1)

    # -- the policies -------------------------------------------------------

    def probed(self, core) -> tuple[str, dict]:
        """Let the realm's app run its probes; return both reports."""
        out = core.realm_dir()
        (out / app.GO).touch(exist_ok=False)
        deadline = time.monotonic() + 60.0
        while True:
            try:
                rungs = json.loads((out / app.RUNGS).read_text())
                return (out / PROBE_OUT).read_text(), rungs
            except (OSError, ValueError):
                pass
            if core.proc.poll() is not None or time.monotonic() > deadline:
                self.fail(
                    f"the realm's app never finished its probes. The realm's log:\n"
                    f"{self.realm_log(core)[-4000:]}"
                )
            time.sleep(0.1)

    def arm(self, landlock: str | None):
        """One realm with the stack live: its reports, its config, its journal."""
        core = self.boot(PAGE, landlock=landlock)
        grant = self.live(core)
        text, rungs = self.probed(core)
        # Not in the control, whose probes were allowed to replace the bus.
        if landlock is None:
            self.follows(grant)
        config = core.realm.read_text()
        core.terminate()
        spawned = [e for e in core.entries() if e["kind"] == "realm_spawned"]
        self.assertEqual(len(spawned), 1)
        return text, rungs, config, spawned[0]["isolation"]

    def outside_a_realm(self) -> seccomp._Report:
        """The syscall probes with no filter: what this kernel itself allows."""
        core = self.core(
            size=seccomp.REALM_SIZE,
            shim=str(self.shim_bin),
            command=self.client,
            args=["--run-ms", "1000", "--syscall-probe", "--probe-out", PROBE_OUT],
            env_allow=tuple(seccomp.WLR_ENV),
            extra_env=seccomp.WLR_ENV,
            isolation="off",
        )
        path = core.realm_dir() / PROBE_OUT
        deadline = time.monotonic() + 30.0
        while time.monotonic() < deadline:
            report = seccomp._Report(path.read_text() if path.exists() else "")
            if report.complete:
                core.terminate()
                return report
            time.sleep(0.05)
        self.fail(f"no complete probe report at {path}:\n{core.output()[-4000:]}")

    @unittest.skipIf(
        CORE_WRAPPER,
        "VITRIN_CORE_WRAPPER puts a tracer on every process, and the ptrace row's control "
        "needs a process nobody traces",
    )
    def test_both_policies_hold_beside_the_live_stack(self) -> None:
        table = seccomp._Table(
            subprocess.run(
                [str(VITRIND), "--print-seccomp"], capture_output=True, text=True, check=True
            ).stdout
        )
        self.assertTrue(table.rows, table.raw)

        text, rungs, config, isolation = self.arm(None)
        off_text, off_rungs, off_config, off_isolation = self.arm("off")
        self.assertEqual(config, off_config, "the two realms must differ only in --landlock")
        self.assertEqual(isolation["landlock"]["requested"], "highest")
        self.assertGreaterEqual(isolation["landlock"]["obtained_rung"], LANDLOCK_MIN_ABI)
        self.assertTrue(isolation["landlock"]["app_domain"])
        self.assertEqual(off_isolation["landlock"]["obtained_rung"], 0)

        seccomp.assert_every_row(
            self, table, seccomp._Report(text), self.outside_a_realm()
        )
        self.every_landlock_rung(
            confinement._Probe(text), rungs, confinement._Probe(off_text), off_rungs
        )
        print(
            f"[a11y-confinement] {len(table.rows)} seccomp rows and the Landlock rungs held "
            f"beside the live stack, at rung {isolation['landlock']['obtained_rung']}"
        )

    def every_landlock_rung(self, on, on_rungs: dict, off, off_rungs: dict) -> None:
        """`on` is the shipped default, `off` the same realm with no ruleset."""
        for path in SCAFFOLDING:
            self.assertEqual((on.outcome(path), on.err(path)), ("fail", errno.EACCES), on.raw)
            self.assertEqual(off.outcome(path), "ok", off.raw)
        for path in GRANTED:
            self.assertEqual((on.outcome(path), off.outcome(path)), ("ok", "ok"), path)

        # The app's own domain on the runtime directory (P2.6.11).
        self.assertEqual(on.sockop("connect", confinement.WAYLAND_SOCKET), (0, 0), on.raw)
        for path in confinement.OWNED_SOCKETS:
            for op in ("rename", "unlink"):
                self.assertEqual(on.sockop(op, path), (-1, errno.EACCES), on.raw)
            self.assertEqual(on.sockop("bind", path), (-1, errno.EADDRINUSE), on.raw)
            for op in ("rename", "unlink", "bind"):
                self.assertEqual(off.sockop(op, path), (0, 0), off.raw)
        self.assertEqual(
            on.sockop("bind", confinement.FRESH_SOCKET), (-1, errno.EACCES), on.raw
        )
        self.assertEqual(off.sockop("bind", confinement.FRESH_SOCKET), (0, 0), off.raw)

        # Rungs 1 to 3 inside the granted trees: nothing the realm owns is lost.
        steps = ("mkdir", "create", "truncate", "unlink", "recreate", "reparent")
        works = dict.fromkeys(steps, 0)
        for root in OWN_TREES:
            self.assertEqual(on_rungs["trees"][root], works, root)
        for root, answers in off_rungs["trees"].items():
            self.assertEqual(answers, works, f"{root} at --landlock=off")
        runtime = dict(on_rungs["trees"][IN_REALM_RUNTIME_DIR])
        # EXDEV is Landlock's word for a move only REFER would allow; the app's
        # domain withholds the removal as well, which answers EACCES.
        self.assertIn(runtime.pop("reparent"), (errno.EACCES, errno.EXDEV))
        self.assertEqual(
            runtime,
            {"mkdir": 0, "create": 0, "truncate": 0, "unlink": errno.EACCES, "recreate": 0},
        )

        # Rung 3 where truncation is not granted, and rung 5's device ioctls.
        self.assertEqual((on_rungs["proc-write"], off_rungs["proc-write"]), (0, 0))
        self.assertEqual(
            (on_rungs["proc-truncate"], off_rungs["proc-truncate"]), (errno.EACCES, 0)
        )
        self.assertEqual(
            (on_rungs["null-ioctl"], off_rungs["null-ioctl"]), (errno.EACCES, errno.ENOTTY)
        )
        self.assertEqual((on_rungs["pty-ioctl"], off_rungs["pty-ioctl"]), (0, 0))


if __name__ == "__main__":
    unittest.main()
