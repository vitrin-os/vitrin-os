# SPDX-License-Identifier: MPL-2.0
"""The collector's convergence test (P2.1.4, issue #326). COMPONENT TEST.

Runs the real shim under mock_core.c with the GTK 3 fixture
(tests/a11y_fixture.c) as its app, then scripts at least 200 seeded
mutations spanning the four subscribed signal classes. After EACH one it
checks, in this order:

  1. the mutation is visible on the bus: a fresh walk (a11y_walk.py, an
     independent GDBus client) differs from the walk before it, so a
     mutation that did nothing cannot pass as converged;
  2. the shim's mirror converges to a fresh full walk of the same bus,
     taken anew at every comparison -- never to a value this script
     computed.

At the end it checks the mirror was MAINTAINED rather than rebuilt (one
root walk for the whole run, payloads applied) and that signal storms were
coalesced (a burst of many signals costs far fewer pushes than signals).

Not gate evidence: the fixture is repo-authored and the core is a mock
(CLAUDE.md; the plan's §4 seam table). The gate for unmodified apps is
★P2.1.9.

usage: a11y_converge.py SHIM MOCK_CORE FIXTURE [--mutations N] [--seed S]
"""

import argparse
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time

try:
    import a11y_walk
except ImportError as e:  # python3-gi missing
    print("SKIP: the convergence walker needs python3-gi (%s)" % e)
    sys.exit(77)

CLASSES = ("children-changed", "state-changed", "text-changed", "property-change")
WORDS = ["kiwi", "lime", "fig", "plum", "é", "世界", "a b", 'q"uote', "back\\slash"]


def fail(msg, ctx):
    sys.stderr.write("FAIL: %s\n" % msg)
    for name in ("shim.log", "core.log"):
        p = os.path.join(ctx["rt"], name)
        if os.path.exists(p):
            with open(p, errors="replace") as f:
                sys.stderr.write("---- %s (tail) ----\n%s\n" % (name, "".join(f.readlines()[-40:])))
    sys.exit(1)


def read_mirror(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except FileNotFoundError:
        return None, []
    lines = data.split(b"\n")
    header = dict(kv.split(b"=", 1) for kv in lines[0].split()[2:])
    return {k.decode(): int(v) for k, v in header.items()}, [l for l in lines[1:] if l]


def converge(ctx, conn, what, timeout=10.0):
    """Wait until the mirror equals a fresh walk; return (header, walk)."""
    deadline = time.monotonic() + timeout
    while True:
        header, mirror = read_mirror(ctx["mirror"])
        walk = a11y_walk.walk(conn)
        if header is not None and header["pending"] == 0 and mirror == walk and walk:
            return header, walk
        if time.monotonic() > deadline:
            diff = "\n".join(
                "  mirror: %r\n  walk:   %r" % (m, w)
                for m, w in zip(mirror + [b""] * len(walk), walk + [b""] * len(mirror))
                if m != w)
            fail("%s: the mirror did not converge to a fresh walk in %.0fs; header %s\n%s"
                 % (what, timeout, header, diff), ctx)
        time.sleep(0.02)


class Driver:
    def __init__(self, ctx, conn, seed):
        self.ctx, self.conn = ctx, conn
        self.rng = random.Random(seed)
        self.kids = ["check", "label", "check"]  # the fixture's inner box
        self.text = ""
        self.fd = None
        self.sent = 0
        self.counts = {c: 0 for c in CLASSES}
        self.serial = 0
        self.packed = 0

    def send(self, line):
        if self.fd is None:
            self.fd = os.open(self.ctx["cmd"], os.O_WRONLY)
        os.write(self.fd, (line + "\n").encode())
        self.sent += 1
        deadline = time.monotonic() + 10
        want = ("ack %d" % self.sent).encode()
        while time.monotonic() < deadline:
            with open(self.ctx["acks"], "rb") as f:
                done = f.read().split(b"\n")
            if want in done:
                return
            if ("nak %d" % self.sent).encode() in done:
                fail("the fixture refused %r" % line, self.ctx)
            time.sleep(0.005)
        fail("the fixture never acknowledged %r" % line, self.ctx)

    def word(self):
        self.serial += 1
        return "%s-%d" % (self.rng.choice(WORDS), self.serial)

    def mutation(self, cls):
        """One command of class `cls` that changes the tree."""
        r = self.rng
        n = len(self.kids)
        if cls == "children-changed":
            # A packed child's removal is silent until a later add has put
            # it in GtkContainerAccessible's list (a11y.h): never removed
            # before that, as a real app's silent removal is not something
            # a push mirror can see.
            removable = [i for i, k in enumerate(self.kids) if k != "packed"]
            if len(removable) > 1 and (n >= 10 or r.random() < 0.45):
                i = r.choice(removable)
                del self.kids[i]
                return "remove %d" % i
            kind = r.choice(["check", "label", "pack"])
            if kind == "pack":
                # Not announced by the bridge: the climb's case (a11y.h).
                self.packed += 1
                self.kids.append("packed")
                return "pack-check %s" % self.word()
            self.kids = ["check" if k == "packed" else k for k in self.kids]
            self.kids.append(kind)
            return "add-%s %s" % (kind, self.word())
        if cls == "state-changed":
            checks = [i for i, k in enumerate(self.kids) if k in ("check", "packed")]
            if checks and r.random() < 0.6:
                return "toggle %d" % r.choice(checks)
            return "sensitive %d" % r.randrange(n)
        if cls == "text-changed":
            if self.text and r.random() < 0.4:
                a = r.randrange(len(self.text))
                b = r.randint(a + 1, len(self.text))
                self.text = self.text[:a] + self.text[b:]
                return "delete %d %d" % (a, b)
            w = self.word()
            if r.random() < 0.15:
                # GTK reports an append at -1 as offset -1: the collector's
                # refetch path, kept exercised on purpose.
                self.text += w
                return "insert -1 %s" % w
            pos = r.randint(0, len(self.text))
            self.text = self.text[:pos] + w + self.text[pos:]
            return "insert %d %s" % (pos, w)
        i = r.randrange(n)
        return "%s %d %s" % (r.choice(["name", "desc"]), i, self.word())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("shim")
    ap.add_argument("mock_core")
    ap.add_argument("fixture")
    ap.add_argument("--mutations", type=int, default=240)
    ap.add_argument("--seed", type=int, default=326)
    args = ap.parse_args()
    args.shim, args.mock_core, args.fixture = (
        os.path.abspath(p) for p in (args.shim, args.mock_core, args.fixture))
    if args.mutations < 200:
        sys.exit("the criterion is >= 200 mutations")

    rt = tempfile.mkdtemp(prefix="vitrin-a11y.", dir="/tmp")
    os.chmod(rt, 0o700)
    ctx = {"rt": rt, "mirror": os.path.join(rt, "mirror"),
           "cmd": os.path.join(rt, "cmd"), "acks": os.path.join(rt, "acks")}
    os.mkfifo(ctx["cmd"], 0o600)
    open(ctx["acks"], "w").close()
    env = {k: v for k, v in os.environ.items()
           if k not in ("WAYLAND_DISPLAY", "DISPLAY", "GTK_A11Y", "NO_AT_BRIDGE")}
    env.update(XDG_RUNTIME_DIR=rt, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
               WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1",
               GDK_BACKEND="wayland")
    argv = [args.mock_core, "--size", "640x480", "--run-ms", "600000", "--",
            args.shim, "--socket", "a11y-0", "--a11y-mirror", ctx["mirror"], "--",
            args.fixture, "--commands", ctx["cmd"], "--acks", ctx["acks"]]
    with open(os.path.join(rt, "core.log"), "wb") as out, \
            open(os.path.join(rt, "shim.log"), "wb") as err:
        core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)
    try:
        run(ctx, args, core)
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


def check_push_tree(ctx, header):
    """P2.1.5: every push went up as push_tree, the mock core accepted each
    envelope (sealed, long enough, a strictly increasing serial), and the
    last tree carries one node per node of the converged mirror."""
    time.sleep(1.0)  # the last push rides the next commit, one tick away
    with open(os.path.join(ctx["rt"], "core.log"), "rb") as f:
        log = f.read().decode("utf-8", "replace").splitlines()
    bad = [l for l in log if l.startswith("FAIL")]
    if bad:
        fail("the mock core refused what the shim sent: %s" % bad[:3], ctx)
    trees = [l for l in log if l.startswith("EV push_tree ")]
    if not trees:
        fail("no push_tree reached the core", ctx)
    last = dict(kv.split("=", 1) for kv in trees[-1].split()[2:])
    # P2.5.5: each push is named by its producer right before it, and every
    # tree here came from the accessibility bridge.
    sources = {dict(kv.split("=", 1) for kv in t.split()[2:]).get("source") for t in trees}
    if sources != {"bridge"}:
        fail("the pushes were named %s, not only bridge (set_tree_source)"
             % sorted(map(str, sources)), ctx)
    _, mirror = read_mirror(ctx["mirror"])
    if int(last["nodes"]) != len(mirror):
        fail("the last pushed tree has %s nodes, the converged mirror %d"
             % (last["nodes"], len(mirror)), ctx)
    print("OK: %d push_tree messages for %d pushes, serials 1..%s, the last one "
          "%s nodes = the mirror's" % (len(trees), header["pushes"], last["version"],
                                        last["nodes"]))


def check_described(ctx):
    """GHSA-mfwp-6fhv-hw52: the bridge vouches for a frame only after a sweep
    that began later, so no commit with changed pixels carries
    `mark_described`; and once the app rests, it does vouch: the last commit is
    a marked one, and none follows it."""
    log = os.path.join(ctx["rt"], "core.log")
    deadline = time.monotonic() + 10
    while True:
        with open(log, "rb") as f:
            lines = f.read().decode("utf-8", "replace").splitlines()
        commits = [dict(kv.split("=", 1) for kv in l.split()[2:])
                   for l in lines if l.startswith("EV commit ")]
        shown, early = None, []
        for c in commits:
            if c["buffer_id"] != "0":
                if c["described"] == "1" and c["digest"] != shown:
                    early.append(c["n"])
                shown = c["digest"]
        if early:
            fail("%d commits carried new pixels and the bridge's mark, first n=%s"
                 % (len(early), early[0]), ctx)
        if commits and commits[-1]["described"] == "1":
            # A mark that made the shim send another frame would never rest.
            time.sleep(1.0)
            with open(log, "rb") as f:
                after = f.read().count(b"EV commit ")
            if after == len(commits):
                break
        if time.monotonic() > deadline:
            fail("the app rests, but its last frame was never marked described, or "
                 "commits went on after the mark", ctx)
        time.sleep(0.1)
    print("OK: %d of %d commits marked described, none with new pixels, the last one is"
          % (sum(c["described"] == "1" for c in commits), len(commits)))


def run(ctx, args, core):
    deadline = time.monotonic() + 30
    while read_mirror(ctx["mirror"])[0] is None:
        if core.poll() is not None or time.monotonic() > deadline:
            fail("the shim never pushed a mirror (no walk at surface map?)", ctx)
        time.sleep(0.05)
    conn = a11y_walk.connect("unix:path=%s" % os.path.join(ctx["rt"], "a11y-bus"))
    header, walk = converge(ctx, conn, "the initial walk", timeout=20)
    print("OK: the initial walk converged (%d nodes, walks=%d)" % (len(walk), header["walks"]))

    d = Driver(ctx, conn, args.seed)
    # One child list grows by WIDE at once: six reads a node is 180 reads,
    # past the bus daemon's 128 pending replies a connection, which the
    # collector's read queue keeps it under (a11y.h, VITRIN_A11Y_MAX_INFLIGHT).
    # A collector that crossed it got LimitsExceeded back and recorded empty
    # fields, which no fresh walk matches.
    WIDE = 30
    d.send("add-many %d" % WIDE)
    d.kids = ["check" if k == "packed" else k for k in d.kids] + ["label"] * WIDE
    header, walk = converge(ctx, conn, "a child list grown by %d at once" % WIDE)
    print("OK: a child list grown by %d at once converged (%d nodes)" % (WIDE, len(walk)))

    bursts = []
    for k in range(args.mutations):
        cls = CLASSES[k % 4] if k < 8 else d.rng.choice(CLASSES)
        cmd = d.mutation(cls)
        before = walk
        d.send(cmd)
        if a11y_walk.walk(conn) == before:
            fail("mutation %d (%s) changed nothing a fresh walk can see" % (k + 1, cmd), ctx)
        header, walk = converge(ctx, conn, "mutation %d (%s)" % (k + 1, cmd))
        d.counts[cls] += 1
        if (k + 1) % 40 == 0:
            pre = header
            d.send("burst 25")
            header, walk = converge(ctx, conn, "the burst after mutation %d" % (k + 1))
            bursts.append((header["applied"] - pre["applied"], header["pushes"] - pre["pushes"]))
    print("OK: %d scripted mutations, each converged to a fresh full walk: %s"
          % (args.mutations, ", ".join("%s %d" % (c, d.counts[c]) for c in CLASSES)))

    if min(d.counts.values()) < 20:
        fail("a signal class was barely exercised: %s" % d.counts, ctx)
    if header["walks"] != 1:
        fail("the root was walked %d times: the mirror was rebuilt, not maintained"
             % header["walks"], ctx)
    if header["refetches"] == 0:
        fail("no signal was ever re-read: the refetch path went unexercised", ctx)
    if d.packed == 0:
        fail("no unannounced child was added: the climb went unexercised", ctx)
    with open(os.path.join(ctx["rt"], "shim.log"), errors="replace") as f:
        climbed = sum(1 for line in f if "signalled unannounced" in line)
    if climbed == 0:
        fail("%d unannounced children converged with no climb in the log" % d.packed, ctx)
    if header["applied"] < args.mutations:
        fail("only %d signals were applied from their payload for %d mutations"
             % (header["applied"], args.mutations), ctx)
    for applied, pushes in bursts:
        # The rule is one push per dispatch round (a11y.h), so how many
        # pushes a burst costs depends on how many rounds its signals arrive
        # over. What must hold is that rounds merged them: fewer pushes than
        # signals, in every burst.
        if applied < 50 or pushes >= applied:
            fail("a burst applied %d signals in %d pushes: storms are not coalesced"
                 % (applied, pushes), ctx)
    print("OK: maintained, not rebuilt: walks=1 signals=%d applied=%d ignored=%d "
          "refetches=%d pushes=%d errors=%d"
          % tuple(header[k] for k in ("signals", "applied", "ignored", "refetches",
                                      "pushes", "errors")))
    print("OK: %d unannounced children were found by a climb (%d re-reads)"
          % (d.packed, climbed))
    print("OK: %d bursts coalesced: %s" % (len(bursts), ", ".join(
        "%d signals in %d pushes" % b for b in bursts)))
    check_push_tree(ctx, header)
    check_described(ctx)
    d.send("quit")
    print("PASS: shim/tests/a11y_converge.py (COMPONENT test against mock_core.c "
          "and a repo-authored fixture; the gate for unmodified apps is P2.1.9)")


if __name__ == "__main__":
    main()
