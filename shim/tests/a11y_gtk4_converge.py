# SPDX-License-Identifier: MPL-2.0
"""The collector's GTK 4 convergence test (P2.1.4, issue #326). COMPONENT TEST.

Runs the real shim under mock_core.c with tests/a11y_gtk4_fixture.py as its
app, RUNS times, and each time checks that the shim's mirror converges to a
fresh full walk of the same bus (a11y_walk.py, an independent GDBus client)
with one root walk. What it guards (a11y.h): the collector's read queue,
since the fixture's wide box asks for more reads at once than the bus
daemon keeps pending for one connection, and the order of the Embed reply
and the walk, since GTK 4 lists its window only once its Embed is answered.
Measured before either fix on 2026-12-18 against an unmodified GTK 4 app
of 60 nodes: the mirror was complete in 1 run of 12.

Not gate evidence: the fixture is repo-authored and the core is a mock
(CLAUDE.md). The gate for unmodified apps is P2.1.9. Without python3-gi or
GTK 4's introspection data it reports SKIP (exit 77), never PASS.

usage: a11y_gtk4_converge.py SHIM MOCK_CORE FIXTURE [--runs N]
"""

import argparse
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

try:
    import gi

    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk  # noqa: F401
except (ImportError, ValueError) as e:
    print("SKIP: the GTK 4 fixture needs python3-gi and GTK 4's typelib (%s)" % e)
    sys.exit(77)

from a11y_converge import converge, fail, read_mirror  # noqa: E402
import a11y_walk  # noqa: E402

WIDE = 40  # a11y_gtk4_fixture.py's


def one_run(args, n):
    rt = tempfile.mkdtemp(prefix="vitrin-a11y4.", dir="/tmp")
    os.chmod(rt, 0o700)
    ctx = {"rt": rt, "mirror": os.path.join(rt, "mirror")}
    env = {k: v for k, v in os.environ.items()
           if k not in ("WAYLAND_DISPLAY", "DISPLAY", "GTK_A11Y", "NO_AT_BRIDGE")}
    env.update(XDG_RUNTIME_DIR=rt, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
               WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1",
               GDK_BACKEND="wayland")
    argv = [args.mock_core, "--size", "640x480", "--run-ms", "600000", "--",
            args.shim, "--socket", "a11y-0", "--a11y-mirror", ctx["mirror"], "--",
            sys.executable, args.fixture]
    with open(os.path.join(rt, "core.log"), "wb") as out, \
            open(os.path.join(rt, "shim.log"), "wb") as err:
        core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)
    try:
        deadline = time.monotonic() + 30
        while read_mirror(ctx["mirror"])[0] is None:
            if core.poll() is not None or time.monotonic() > deadline:
                fail("run %d: the shim never pushed a mirror (no walk at surface map?)" % n, ctx)
            time.sleep(0.05)
        conn = a11y_walk.connect("unix:path=%s" % os.path.join(rt, "a11y-bus"))
        header, walk = converge(ctx, conn, "run %d" % n, timeout=20)
        labels = sum(1 for line in walk if b'name="label-' in line)
        if labels < WIDE:
            fail("run %d: a fresh walk found %d of the fixture's %d labels: the wide "
                 "list this test exists for is not on the bus" % (n, labels, WIDE), ctx)
        if header["walks"] != 1:
            fail("run %d: the root was walked %d times" % (n, header["walks"]), ctx)
        print("OK: run %d converged to a fresh walk (%d nodes, %d in one list; walks=1 "
              "errors=%d)" % (n, len(walk), labels, header["errors"]))
    finally:
        if core.poll() is None:
            core.send_signal(signal.SIGTERM)
            try:
                core.wait(10)
            except subprocess.TimeoutExpired:
                core.kill()
    if os.environ.get("VITRIN_A11Y_KEEP"):
        print("kept: %s (shim.log, core.log, mirror)" % rt)
    else:
        shutil.rmtree(rt, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("shim")
    ap.add_argument("mock_core")
    ap.add_argument("fixture")
    ap.add_argument("--runs", type=int, default=3)
    args = ap.parse_args()
    args.shim, args.mock_core, args.fixture = (
        os.path.abspath(p) for p in (args.shim, args.mock_core, args.fixture))
    for n in range(1, args.runs + 1):
        one_run(args, n)
    print("PASS: shim/tests/a11y_gtk4_converge.py (COMPONENT test against mock_core.c "
          "and a repo-authored fixture; the gate for unmodified apps is P2.1.9)")


if __name__ == "__main__":
    main()
