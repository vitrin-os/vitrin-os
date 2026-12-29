# SPDX-License-Identifier: Apache-2.0
"""A realm running a GTK 4 app under `shim/tests/`, for the gates that need one.

Shared by P2.3.9 (`test_real_reveal_node.py`) and P2.2.11
(`test_real_rows.py`), beside `firefox_realm.py`, whose skip-or-fail policy
this keeps: `VITRIN_SKIP_FIREFOX_GATE=1` or no `VITRIN_C_SHIM_BIN` skips, and a
machine without GTK 4's Python bindings fails once a real run was asked for.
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

from firefox_realm import BOOTS, REALM_SIZE, signature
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
from vitrin_os import errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

SHIM_TESTS = REPO / "shim" / "tests"
#: The system's interpreter: the one the distribution's GTK bindings are for.
PYTHON = "/usr/bin/python3"
GTK4_ENV = {**WLR_ENV, "GDK_BACKEND": "wayland", "GSK_RENDERER": "cairo"}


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


class Gtk4Realm(IntegrationTest):
    """Boot the real chain on a GTK 4 app and drive it as an agent would."""

    #: The test's own ceiling, replacing the harness's 90 s.
    ALARM_S = 300

    def setUp(self) -> None:
        super().setUp()
        signal.alarm(self.ALARM_S)
        if os.environ.get("VITRIN_SKIP_FIREFOX_GATE") == "1":
            self.skipTest(
                "VITRIN_SKIP_FIREFOX_GATE=1 (explicit opt-out): this gate's GTK 4 half runs in "
                "one CI step with its Firefox half"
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

    def boot_app(self, app: pathlib.Path, *args: str, ready, what: str, **options: object):
        """`app`, a file under shim/tests, in a realm: the core, a whole-realm
        grant, and the first observation `ready(tree)` holds for. `options` go
        to the core as they are."""
        work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-gtk4-"))
        self.addCleanup(shutil.rmtree, work, ignore_errors=True)
        for attempt in range(1, BOOTS + 1):
            try:
                core = self.core(
                    size=REALM_SIZE,
                    shim=str(self.shim_bin),
                    command=PYTHON,
                    args=[str(app), *args],
                    env_allow=tuple(GTK4_ENV),
                    extra_env=GTK4_ENV,
                    binds=(str(SHIM_TESTS),),
                    log_file=str(work / "core.log"),
                    **options,
                )
                break
            except CoreFailed as e:
                if "helper_timeout" not in str(e) or attempt == BOOTS:
                    raise
                print(f"gtk4-realm: helper_timeout, boot {attempt} of {BOOTS}",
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
        # GTK lays out and moves its rows after the first tree.
        return core, agent, await_tree(self, agent, ready, what, quiet_s=1.0)
