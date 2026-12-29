# SPDX-License-Identifier: MPL-2.0
"""The bridge's `mark_described` and an app the shim holds back. COMPONENT TEST.

`mark_described` says the tree fits the pixels (a11y.h, DESCRIBED). An app lays
a move out, answers GetExtents for it at once, and draws it only at its next
wl_surface.frame callback, which the shim holds until the core's frame_done.
While it is held, every re-read finds the nodes still, at places nothing is
drawn at yet: that stillness is the shim's own doing and must not earn the
mark.

The app is a11y_silent.py's replay, and its surface is damage-client's, which
asks for callback after callback and draws only at the one after a SIGUSR1. The
mock core sits on every frame_done for HOLD_MS, longer than the re-reads that
settle a move take. Right after a commit, so with the whole hold ahead, the
app's buttons move and its surface is told to draw. From the commit that brings
the moved tree on, no commit may carry the mark until the drawing has gone up.

Nor may a button count as settled before the app has had that callback (a11y.h,
IN TRANSITION): it stands still for the same reason, and an act aimed at it would
be performed.

Then the mark must come, though the app never stops asking for callbacks: a
bridge that never says it would pass the first check and serve nobody.

Not gate evidence: the app is repo-authored and the core is a mock (CLAUDE.md).
The real-app gate is tests/integration/test_real_node_capture.py.

usage: a11y_held.py SHIM MOCK_CORE DAMAGE_CLIENT
"""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import a11y_silent as silent  # SKIPs (77) where python3-gi is missing
import a11y_converge as conv

HOLD_MS = 700
ROUNDS = 3


def events(ctx):
    with open(os.path.join(ctx["rt"], "core.log"), "rb") as f:
        text = f.read().decode("utf-8", "replace")
    lines = text[:text.rfind("\n") + 1].splitlines()
    return [(l.split()[1], dict(kv.split("=", 1) for kv in l.split()[2:]))
            for l in lines if l.startswith(("EV commit ", "EV push_tree "))]


def wait(ctx, start, want, what, timeout=15.0):
    """The index of the first event at or after `start` that `want` accepts."""
    deadline = time.monotonic() + timeout
    while True:
        evs = events(ctx)
        for i in range(start, len(evs)):
            if want(*evs[i]):
                return i
        if time.monotonic() > deadline:
            conv.fail("%s: not within %.0f s; since then: %s" % (what, timeout, evs[start:]), ctx)
        time.sleep(0.01)


def answered(ctx):
    """How many frames the core has answered."""
    with open(os.path.join(ctx["rt"], "core.log"), "rb") as f:
        return f.read().count(b"EV frame_done ")


def header(ctx):
    return conv.read_mirror(ctx["mirror"])[0]


def drew(name, ev):
    return name == "commit" and int(ev["damage_area"]) > 0


def marked(name, ev):
    return name == "commit" and ev["described"] == "1"


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__.rsplit("usage: ", 1)[1])
    shim, mock_core, client = (os.path.abspath(p) for p in sys.argv[1:])
    rt = tempfile.mkdtemp(prefix="vitrin-a11y-held.", dir="/tmp")
    os.chmod(rt, 0o700)
    ctx = {"rt": rt, "mirror": os.path.join(rt, "mirror"),
           "cmd": os.path.join(rt, "cmd"), "acks": os.path.join(rt, "acks")}
    os.mkfifo(ctx["cmd"], 0o600)
    open(ctx["acks"], "w").close()
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
    env.update(XDG_RUNTIME_DIR=rt, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
               WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1")
    argv = [mock_core, "--size", "640x480", "--run-ms", "600000",
            "--frame-delay", str(HOLD_MS), "--",
            shim, "--socket", "a11y-held", "--a11y-mirror", ctx["mirror"], "--",
            sys.executable, os.path.abspath(silent.__file__), "--app", client,
            ctx["cmd"], ctx["acks"], "--draw-on-usr1"]
    with open(os.path.join(rt, "core.log"), "wb") as out, \
            open(os.path.join(rt, "shim.log"), "wb") as err:
        core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)
    try:
        at = wait(ctx, 0, marked, "the app at rest was never described", timeout=40.0)
        print("OK: at rest, still asking for callbacks: described")
        state = {}
        for n in range(1, ROUNDS + 1):
            # The late re-reads of the walk are long over by the first mark; a
            # commit just now means the callback after it is HOLD_MS away.
            seen = len(events(ctx))
            wait(ctx, seen, lambda name, ev: name == "commit", "the app's next commit")
            before = header(ctx)["settled"]
            silent.send(ctx, "move draw", state)
            tree = wait(ctx, seen, lambda name, ev: name == "push_tree", "the moved tree")
            # Nothing may settle until the core has answered a frame once more
            # and the app has had its callback. The count is read first, so a
            # button settled just after that is no failure.
            released, deadline = answered(ctx), time.monotonic() + 15.0
            while True:
                settled = header(ctx)["settled"] - before
                if answered(ctx) > released:
                    break
                if settled:
                    conv.fail("round %d: %d node(s) settled while the shim held the app's "
                              "frame callback" % (n, settled), ctx)
                if time.monotonic() > deadline:
                    conv.fail("round %d: the core never answered the frame" % n, ctx)
                time.sleep(0.01)
            drawn = wait(ctx, tree, drew, "the drawing of the move")
            early = [ev for name, ev in events(ctx)[tree:drawn + 1] if marked(name, ev)]
            if early:
                conv.fail("round %d: the tree was said to describe pixels the app had not "
                          "drawn yet, on commit(s) %s; it drew on commit %s"
                          % (n, [ev["n"] for ev in early], events(ctx)[drawn][1]["n"]), ctx)
            at = wait(ctx, drawn + 1, marked, "the drawn move was never described")
            print("OK: round %d: moved, drawn %d event(s) after its tree, described %d later"
                  % (n, drawn - tree, at - drawn))
    finally:
        if core.poll() is None:
            core.send_signal(signal.SIGTERM)
            try:
                core.wait(10)
            except subprocess.TimeoutExpired:
                core.kill()
    shutil.rmtree(rt, ignore_errors=True)


if __name__ == "__main__":
    main()
