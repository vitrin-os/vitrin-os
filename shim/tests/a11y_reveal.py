# SPDX-License-Identifier: MPL-2.0
"""`vitrin_shim_seat.reveal_node` at the shim (P2.3.9). COMPONENT TEST.

The core names a node by the `source_key` the shim put on it, and the shim asks
the app to scroll that node into view: AT-SPI `Component.ScrollTo`, on the
node's own object. This drives the real shim with a11y_silent.py's replayed app,
which writes down every ScrollTo it is called with, and checks both halves:

  asked      a node with the Component interface, named by its key, gets one
             ScrollTo with type 6 (ANYWHERE);
  not asked  a node without Component, a key no node of the mirror has (the
             app's own object by a path it never listed, a run of a node's
             text, and a native tree's key with no NUL in it), and a key that
             is not hex. The shim calls
             nothing and carries on: a good key works again after them;
  not flooded  a button that never answers ScrollTo is asked MAX_REVEALS times
             and no more, also after the shim's own calls would have timed out
             (which the bus daemon knows nothing of), so the calls it owes an answer for cannot use up the
             bus's replies (a11y.h, VITRIN_A11Y_MAX_REVEALS).

The app is a dozen nodes whose bus name exists only once it runs, so the mock
core's script waits for each key in a file (mock_core.c, `reveal`).

Not gate evidence: the app is repo-authored and the core is a mock (CLAUDE.md).
The real-app gates are tests/integration/test_real_reveal_node.py.

usage: a11y_reveal.py SHIM MOCK_CORE SOLID_CLIENT
"""

import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import a11y_silent as silent  # SKIPs (77) where python3-gi is missing
import a11y_converge as conv
import a11y_walk

ANYWHERE = 6
MAX_REVEALS = 8  # a11y.h, VITRIN_A11Y_MAX_REVEALS
BUS_TIMEOUT_S = 4  # sd-bus's default for one call, 25 s where nobody says


def lines(path):
    with open(path, errors="replace") as f:
        return f.read().splitlines()


def wait(ctx, what, ready, timeout=20.0):
    deadline = time.monotonic() + timeout
    while not ready():
        if time.monotonic() > deadline:
            conv.fail("%s: not within %.0f s" % (what, timeout), ctx)
        time.sleep(0.01)


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__.rsplit("usage: ", 1)[1])
    shim, mock_core, solid = (os.path.abspath(p) for p in sys.argv[1:])
    rt = tempfile.mkdtemp(prefix="vitrin-a11y-reveal.", dir="/tmp")
    os.chmod(rt, 0o700)
    ctx = {"rt": rt, "mirror": os.path.join(rt, "mirror"),
           "cmd": os.path.join(rt, "cmd"), "acks": os.path.join(rt, "acks")}
    os.mkfifo(ctx["cmd"], 0o600)
    open(ctx["acks"], "w").close()
    # (what, the reason the shim's trace gives, the key given the walked nodes)
    cases = [
        ("a toolbar button", "ok", lambda bus, n: b"%s\0%s" % (bus, n["Reload"])),
        ("a label, which has no Component", "no_component",
         lambda bus, n: b"%s\0%s" % (bus, n["Not Secure"])),
        ("an object the app never listed", "no_such_node",
         lambda bus, n: b"%s\0%s" % (bus, silent.PREFIX.encode() + b"unlisted")),
        ("a run of a long text", "no_such_node",
         lambda bus, n: b"%s\0%s\0001" % (bus, n["Reload"])),
        ("a native tree's key", "no_such_node", lambda bus, n: b"save-button"),
        ("a key that is not hex", "malformed_key", lambda bus, n: None),
        ("another toolbar button", "ok", lambda bus, n: b"%s\0%s" % (bus, n["Back"])),
    ]
    mute = lambda bus, n: b"%s\0%s" % (bus, n["Extensions"])  # noqa: E731
    cases += [("a button that never answers", "ok", mute)] * MAX_REVEALS
    cases += [("one more of it", "app_not_answering", mute),
              ("one more after the bus's timeout", "app_not_answering", mute)]
    keys = [os.path.join(rt, "key-%d" % i) for i in range(len(cases))]
    script = os.path.join(rt, "script")
    with open(script, "w") as f:
        f.writelines("reveal emulated %s\n" % k for k in keys)
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
    env.update(XDG_RUNTIME_DIR=rt, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
               WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1",
               SYSTEMD_BUS_TIMEOUT="%ds" % BUS_TIMEOUT_S)
    argv = [mock_core, "--size", "640x480", "--run-ms", "600000", "--input", script, "--",
            shim, "--socket", "a11y-reveal", "--a11y-mirror", ctx["mirror"], "--",
            sys.executable, os.path.abspath(silent.__file__), "--app", solid,
            ctx["cmd"], ctx["acks"]]
    shim_log = os.path.join(rt, "shim.log")
    with open(os.path.join(rt, "core.log"), "wb") as out, open(shim_log, "wb") as err:
        core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)
    try:
        wait(ctx, "the shim's first push",
             lambda: core.poll() is None and conv.read_mirror(ctx["mirror"])[0] is not None, 30.0)
        conn = a11y_walk.connect("unix:path=%s" % os.path.join(rt, "a11y-bus"))
        _, walk = conv.converge(ctx, conn, "the initial walk")
        node = re.compile(rb'\s*(\S+) (\S+) .*? name="([^"]*)"')
        bus, by_name = None, {}
        for line in walk:
            bus, path, name = node.match(line).groups()
            by_name[name.decode()] = path

        def traced():
            return [l for l in lines(shim_log) if "seat-replay:" in l and "event=reveal_node" in l]

        want = []
        for i, (what, reason, key_of) in enumerate(cases):
            key = key_of(bus, by_name)
            if "timeout" in what:
                time.sleep(BUS_TIMEOUT_S + 1)
            with open(keys[i] + ".tmp", "w") as f:
                f.write("not hex!" if key is None else key.hex())
            os.rename(keys[i] + ".tmp", keys[i])
            wait(ctx, "%s: the shim's trace" % what, lambda: len(traced()) > i)
            line = traced()[i]
            if "reason=%s " % reason not in line or "origin=emulated" not in line:
                conv.fail("%s: expected reason=%s, got %s" % (what, reason, line), ctx)
            if reason == "ok":
                want.append("scroll_to %s %d" % (key.split(b"\0")[1].decode(), ANYWHERE))
            print("OK: %s: %s" % (what, reason))
        # The bus keeps one sender's calls in order, so once the last good key's
        # ScrollTo is in, a call made for any key before it would be too.
        wait(ctx, "the app's last ScrollTo", lambda: want[-1] in lines(ctx["acks"]))
        got = [l for l in lines(ctx["acks"]) if l.startswith("scroll_to ")]
        if got != want:
            conv.fail("the app was asked %s, not %s" % (got, want), ctx)
        print("OK: the app was asked to scroll exactly %d times" % len(want))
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
