# SPDX-License-Identifier: MPL-2.0
"""The collector's SILENT REMOVALS, replayed (a11y.h; P2.1.8, #330). COMPONENT TEST.

Firefox ESR 140's chrome drops accessible nodes without sending
children-changed:remove. dbus-monitor on the shim's private bus measured it
on 2026-12-18, in three runs on two pages, and found three traces:

  swap   a child is replaced at its index: children-changed:add names the
         new one, and nothing names the old one (the toolbar's Stop and
         Reload buttons replace each other this way);
  embed  a hypertext's embedded child leaves: text-changed:delete of one
         U+FFFC on the parent, and no children-changed (the urlbar box's
         empty button);
  under  in the same change, a child of that child's sibling leaves with no
         signal at all (the "Not Secure" label under "View site
         information"), and the label's sibling, an image, loses its
         description ("Connection is not secure") with no signal either.

And a fourth, measured the same way on 2026-12-19 (a11y.h, MOVED WITHOUT A
WORD): Firefox moves nodes -- a scroll, a sibling inserted above, a
neighbour's text that grew -- and sends no bounds-changed for any of them:

  move   every toolbar button answers GetExtents with a new place, and
         nothing is sent; only the app's frames go on.

And a fifth, measured on 2026-12-29 (a11y.h, FOCUS LEFT WITHOUT A WORD):

  focus  a node says that the focus came to it, and the one it left says
         nothing: only its GetState tells;
  arrive a node is added with the focus in it: the add is announced, and the
         focus only on the node the collector does not know yet;
  hold   as `focus`, and the app is slow to say what became of the node the
         focus left, until `answer`;
  retext what an element says is in a child of its own, which is replaced: the
         children are announced, and the element's own text is not (Chromium
         159, measured 2026-12-31; a11y.h, TEXT IN THE CHILDREN);
  fill   a list of ROWS rows is added, of which those outside the window say
         that they are not visible;
  scroll its rows move by half of them, and nothing is sent, neither their places
         nor which of them can be seen now (Qt 6's item views, measured
         2026-12-29; a11y.h, STATES OF WHAT MOVED);
  clear  that list goes again, and is announced;
  crowd  CROWD nodes are added and each says that it is focused, which no
         toolkit does and a hostile app can.

The replayed chrome also has a paragraph whose first GetText is answered
with "" and every later one with its text, and nothing is sent between:
what Firefox did, in a realm, to the article page's marker paragraph and
three toolbar buttons (a11y.h, LATE RE-READ). The initial walk converges
only once the collector reads it again.

This script's app (`--app`, run by the shim as its app) is a minimal AT-SPI
app written here, on GDBus. It exports a small tree shaped like that chrome,
embeds it in the shim's registry, maps a Wayland surface (solid-client) so
the collector walks it, and replays the traces on command, sending
nothing else. solid-client re-commits its frame on every frame callback, so
the app's frames go on after each trace, and the relayout sweep they start
is the only thing that lets `move` converge at all. The driver checks after each one that the shim's mirror
converges to a fresh walk (a11y_walk.py), and that the collector counted the
drop as silent.

WHY A REPLAY AND NOT THE GTK FIXTURE. GTK 3 drops a packed child silently
too (a11y.h), but its next added child signals before its add is announced,
so the climb re-reads the list anyway and a collector without rechecks
converges as well. Firefox's new chrome children send nothing first. A test
that a collector without rechecks also passes is no test of them.

Not gate evidence: the app is repo-authored and the core is a mock
(CLAUDE.md). The real-app check is the semantic coverage matrix's Firefox
column (tests/integration/test_semantic_coverage.py).

usage: a11y_silent.py SHIM MOCK_CORE SOLID_CLIENT
"""

import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

try:
    from gi.repository import Gio, GLib
    import a11y_converge as conv
    import a11y_walk
except ImportError as e:  # python3-gi missing
    print("SKIP: the replay needs python3-gi (%s)" % e)
    sys.exit(77)

PREFIX = "/org/a11y/atspi/accessible/"
ROOT = PREFIX + "root"
OBJ = "\ufffc"
FOCUSED = 1 << 12  # AT-SPI's state, in GetState's first word
CROWD = 300
VISIBLE = 1 << 30 | 1 << 25  # ... and SHOWING
ROWS, ROW_H, VIEW_H = 150, 20, 480

INTROSPECTION = Gio.DBusNodeInfo.new_for_xml("""<node>
<interface name="org.a11y.atspi.Accessible">
  <method name="GetRole"><arg direction="out" type="u"/></method>
  <method name="GetState"><arg direction="out" type="au"/></method>
  <method name="GetInterfaces"><arg direction="out" type="as"/></method>
  <method name="GetChildren"><arg direction="out" type="a(so)"/></method>
  <method name="GetChildAtIndex">
    <arg direction="in" type="i"/><arg direction="out" type="(so)"/>
  </method>
  <method name="GetAttributes"><arg direction="out" type="a{ss}"/></method>
  <property name="ChildCount" type="i" access="read"/>
  <property name="Name" type="s" access="read"/>
  <property name="Description" type="s" access="read"/>
  <property name="Parent" type="(so)" access="read"/>
</interface>
<interface name="org.a11y.atspi.Text">
  <method name="GetText">
    <arg direction="in" type="i"/><arg direction="in" type="i"/>
    <arg direction="out" type="s"/>
  </method>
</interface>
<interface name="org.a11y.atspi.Component">
  <method name="GetExtents">
    <arg direction="in" type="u"/><arg direction="out" type="(iiii)"/>
  </method>
  <method name="ScrollTo">
    <arg direction="in" type="u"/><arg direction="out" type="b"/>
  </method>
</interface>
<interface name="org.a11y.atspi.Table">
  <property name="NRows" type="i" access="read"/>
</interface>
</node>""")
ACCESSIBLE, TEXT, COMPONENT, TABLE = INTROSPECTION.interfaces
NULL = ("", "/org/a11y/atspi/null")


class App:
    """The replayed chrome: a toolbar of buttons and a hypertext box."""

    VERBS = ("swap", "embed", "move", "move draw", "focus", "arrive", "hold", "answer",
             "retext", "fill", "scroll", "clear", "crowd")

    def __init__(self, conn):
        self.conn = conn
        self.me = conn.get_unique_name()
        self.nodes = {}
        self.regs = {}
        self.serial = 0
        self.focused = None
        self.slow, self.owed = None, []  # `hold`: whose GetState waits, and the calls
        self.crowded = set()
        self.rows = "none"
        self.item = None
        self.on_scroll_to = lambda path, kind: True  # whether to answer it
        self.late, self.late_told = None, False
        root = self.add(None, "root", 75, "replay")
        self.build(self.add(root, None, 23, "Replay"))

    def build(self, frame):
        self.frame = frame
        self.bar = self.add(frame, None, 63, "Navigation")
        for i, name in enumerate(("Back", "Reload", "Extensions")):
            self.add(self.bar, None, 43, name, ext=[8 + 90 * i, 8, 80, 32])
        self.box = self.add(frame, None, 39, "", text=OBJ * 3)
        self.add(self.box, None, 43, "")
        self.site = self.add(self.box, None, 43, "View site information")
        self.icon = self.add(self.site, None, 27, "", desc="Connection is not secure")
        self.add(self.site, None, 29, "Not Secure")
        self.add(self.box, None, 43, "Bookmark this page")
        self.late = self.add(frame, None, 73, "", text="browse:load:0")

    def add(self, parent, name, role, label, text=None, desc="", ext=None, attrs=None,
            n_rows=None, at=None):
        if name is None:
            self.serial += 1
            name = str(self.serial)
        path = PREFIX + name
        self.nodes[path] = {"role": role, "name": label, "desc": desc, "text": text,
                            "kids": [], "parent": parent, "ext": ext,
                            "attrs": attrs or {}, "n_rows": n_rows}
        if parent is not None:
            kids = self.nodes[parent]["kids"]
            kids.insert(len(kids) if at is None else at, path)
        ids = [self.conn.register_object(path, ACCESSIBLE, self.call, self.prop, None)]
        if text is not None:
            ids.append(self.conn.register_object(path, TEXT, self.call, None, None))
        if ext is not None:
            ids.append(self.conn.register_object(path, COMPONENT, self.call, None, None))
        if n_rows is not None:
            ids.append(self.conn.register_object(path, TABLE, self.call, self.prop, None))
        self.regs[path] = ids
        return path

    def forget(self, path):
        """Drop a node as Firefox does: out of its parent's list, no signal."""
        node = self.nodes.pop(path)
        for kid in list(node["kids"]):
            self.forget(kid)
        if node["parent"] in self.nodes:
            self.nodes[node["parent"]]["kids"].remove(path)
        for i in self.regs.pop(path):
            self.conn.unregister_object(i)

    def call(self, conn, sender, path, iface, method, params, inv):
        n = self.nodes.get(path)
        if n is None:
            inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownObject", path)
            return
        if method == "GetRole":
            inv.return_value(GLib.Variant("(u)", (n["role"],)))
        elif method == "GetState":
            if path == self.slow:
                self.owed.append(inv)
                return
            focused = FOCUSED if path == self.focused or path in self.crowded else 0
            states = 0x43080100 | focused
            if n["parent"] == self.rows and not -ROW_H < n["ext"][1] < VIEW_H:
                states &= ~VISIBLE
            inv.return_value(GLib.Variant("(au)", ([states, 0],)))
        elif method == "GetInterfaces":
            ifaces = ["org.a11y.atspi.Accessible"]
            if n["text"] is not None:
                ifaces.append("org.a11y.atspi.Text")
            if n["ext"] is not None:
                ifaces.append("org.a11y.atspi.Component")
            if n["n_rows"] is not None:
                ifaces.append("org.a11y.atspi.Table")
            inv.return_value(GLib.Variant("(as)", (ifaces,)))
        elif method == "GetChildren":
            inv.return_value(GLib.Variant("(a(so))", ([(self.me, k) for k in n["kids"]],)))
        elif method == "GetChildAtIndex":
            i, kids = params.unpack()[0], n["kids"]
            ref = (self.me, kids[i]) if 0 <= i < len(kids) else NULL
            inv.return_value(GLib.Variant("((so))", (ref,)))
        elif method == "GetAttributes":
            inv.return_value(GLib.Variant("(a{ss})", (n["attrs"],)))
        elif method == "GetText":
            text = n["text"]
            if path == self.late and not self.late_told:
                self.late_told = True
                text = ""  # answered too early, and never signalled
            inv.return_value(GLib.Variant("(s)", (text,)))
        elif method == "GetExtents":
            inv.return_value(GLib.Variant("((iiii))", (tuple(n["ext"]),)))
        elif method == "ScrollTo":
            if self.on_scroll_to(path, params.unpack()[0]):
                inv.return_value(GLib.Variant("(b)", (True,)))
        else:
            inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)

    def prop(self, conn, sender, path, iface, prop):
        n = self.nodes[path]
        if prop == "Name":
            return GLib.Variant("s", n["name"])
        if prop == "Description":
            return GLib.Variant("s", n["desc"])
        if prop == "ChildCount":
            return GLib.Variant("i", len(n["kids"]))
        if prop == "NRows":
            return GLib.Variant("i", n["n_rows"])
        parent = n["parent"] or "/org/a11y/atspi/null"
        return GLib.Variant("(so)", (self.me, parent))

    def emit(self, path, member, kind, d1, d2, any_data):
        self.conn.emit_signal(None, path, "org.a11y.atspi.Event.Object", member,
                              GLib.Variant("(siiva{sv})", (kind, d1, d2, any_data, {})))

    def swap(self):
        """The toolbar's second button is replaced at its index (trace 1)."""
        old = self.nodes[self.bar]["kids"][1]
        label = "Stop" if self.nodes[old]["name"] == "Reload" else "Reload"
        ext = self.nodes[old]["ext"]
        self.forget(old)
        new = self.add(self.bar, None, 43, label, ext=ext)
        kids = self.nodes[self.bar]["kids"]
        kids.insert(1, kids.pop())
        self.emit(self.bar, "ChildrenChanged", "add/system", 1, 0,
                  GLib.Variant("(so)", (self.me, new)))

    def embed(self):
        """The box's first embedded child leaves, announced only by its U+FFFC
        (trace 2), and under its sibling a label leaves and an image loses its
        description, both unannounced (3)."""
        self.forget(self.nodes[self.box]["kids"][0])
        self.forget(self.nodes[self.site]["kids"][1])
        self.nodes[self.icon]["desc"] = ""
        self.nodes[self.box]["text"] = self.nodes[self.box]["text"][1:]
        self.emit(self.box, "TextChanged", "delete/system", 0, 1, GLib.Variant("s", OBJ))

    def move(self):
        """Every toolbar button moves 40 px right, and nothing says so
        (trace 4: a scroll or a reflow in Firefox)."""
        for k in self.nodes[self.bar]["kids"]:
            self.nodes[k]["ext"][0] += 40

    def focus(self):
        """The focus goes to the toolbar's next button, which says so. The one
        it leaves does not (trace 5)."""
        kids = self.nodes[self.bar]["kids"]
        self.focused = kids[(kids.index(self.focused) + 1) % len(kids) if self.focused else 0]
        self.emit(self.focused, "StateChanged", "focused", 1, 0, GLib.Variant("i", 0))

    def hold(self):
        """As `focus`, but the button it leaves does not answer yet."""
        self.slow = self.focused
        self.focus()

    def answer(self):
        self.slow, owed, self.owed = None, self.owed, []
        for inv in owed:
            inv.return_value(GLib.Variant("(au)", ([0x43080100, 0],)))

    def retext(self):
        """The item says something else: its leaf is replaced (Chromium)."""
        old = self.item and self.nodes[self.item]["kids"][0]
        n = 1 + int(self.nodes[old]["name"].split()[1]) if old else 1
        if old is None:
            self.item = self.add(self.frame, None, 32, "", text="Contact 1")
            self.add(self.item, None, 116, "Contact 1")
            self.emit(self.frame, "ChildrenChanged", "add", len(self.nodes[self.frame]["kids"]) - 1,
                      0, GLib.Variant("(so)", (self.me, self.item)))
            return
        self.forget(old)
        self.nodes[self.item]["text"] = "Contact %d" % n
        new = self.add(self.item, None, 116, "Contact %d" % n)
        self.emit(self.item, "ChildrenChanged", "remove", 0, 0,
                  GLib.Variant("(so)", (self.me, old)))
        self.emit(self.item, "ChildrenChanged", "add", 0, 0,
                  GLib.Variant("(so)", (self.me, new)))

    def fill(self):
        self.rows = self.add(self.frame, None, 31, "Messages", ext=[0, 0, 640, VIEW_H])
        for i in range(ROWS):
            self.add(self.rows, None, 32, "Message %d" % i, ext=[0, ROW_H * i, 600, ROW_H])
        self.emit(self.frame, "ChildrenChanged", "add", len(self.nodes[self.frame]["kids"]) - 1, 0,
                  GLib.Variant("(so)", (self.me, self.rows)))

    def scroll(self):
        for row in self.nodes[self.rows]["kids"]:
            self.nodes[row]["ext"][1] -= ROWS // 2 * ROW_H

    def clear(self):
        """The list goes, and is announced, so that no later walk is over it."""
        at = self.nodes[self.frame]["kids"].index(self.rows)
        gone, self.rows = self.rows, "none"
        self.forget(gone)
        self.emit(self.frame, "ChildrenChanged", "remove", at, 0,
                  GLib.Variant("(so)", (self.me, gone)))

    def crowd(self):
        """Fields that all say they have the focus, and go on saying it."""
        for i in range(CROWD):
            new = self.add(self.frame, None, 79, "field %d" % i)
            self.crowded.add(new)
            self.emit(self.frame, "ChildrenChanged", "add/system",
                      len(self.nodes[self.frame]["kids"]) - 1, 0,
                      GLib.Variant("(so)", (self.me, new)))
        for new in self.crowded:
            self.emit(new, "StateChanged", "focused", 1, 0, GLib.Variant("i", 0))

    def arrive(self):
        """A field is added at the end of the window with the focus in it."""
        self.focused = self.add(self.frame, None, 79, "Find")
        self.emit(self.focused, "StateChanged", "focused", 1, 0, GLib.Variant("i", 0))
        self.emit(self.frame, "ChildrenChanged", "add/system",
                  len(self.nodes[self.frame]["kids"]) - 1, 0,
                  GLib.Variant("(so)", (self.me, self.focused)))


def app(client, cmd_path, acks_path, *client_args, cls=App):
    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    replay = cls(conn)

    def scroll_to(path, kind):
        with open(acks_path, "a") as f:
            f.write("scroll_to %s %d\n" % (path, kind))
        return replay.nodes[path]["name"] != "Extensions"  # a11y_reveal.py's mute

    replay.on_scroll_to = scroll_to
    conn.call_sync("org.a11y.atspi.Registry", ROOT, "org.a11y.atspi.Socket", "Embed",
                   GLib.Variant("((so))", ((replay.me, ROOT),)), GLib.VariantType("((so))"),
                   Gio.DBusCallFlags.NONE, 5000, None)
    surface = replay.surface = subprocess.Popen([client, "--run-ms", "600000", *client_args])
    loop = GLib.MainLoop()

    def run(line, n):
        verb = line.strip()
        ok = verb in replay.VERBS
        if ok:
            getattr(replay, verb.split()[0])()
            conn.flush_sync(None)
        if verb == "move draw":  # a11y_held.py: drawn at the next callback
            surface.send_signal(signal.SIGUSR1)
        with open(acks_path, "a") as f:
            f.write("%s %d\n" % ("ack" if ok else "nak", n))
        if verb == "quit":
            loop.quit()
        return False

    def reader():
        with open(cmd_path) as f:
            for n, line in enumerate(f, 1):
                GLib.idle_add(run, line, n)
        GLib.idle_add(loop.quit)

    threading.Thread(target=reader, daemon=True).start()
    loop.run()
    surface.terminate()


def send(ctx, line, state):
    if state.get("fd") is None:
        state["fd"] = os.open(ctx["cmd"], os.O_WRONLY)
    os.write(state["fd"], (line + "\n").encode())
    state["sent"] = state.get("sent", 0) + 1
    want = ("ack %d" % state["sent"]).encode()
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        with open(ctx["acks"], "rb") as f:
            if want in f.read().split(b"\n"):
                return
        time.sleep(0.005)
    conv.fail("the replay never acknowledged %r" % line, ctx)


def settle(ctx, pre, want, what, timeout=5.0):
    """Wait until `want` more nodes were marked in transition since `pre`
    and as many settled again; return the header that says so."""
    deadline = time.monotonic() + timeout
    while True:
        header, _ = conv.read_mirror(ctx["mirror"])
        marked = header["transitions"] - pre["transitions"]
        settled = header["settled"] - pre["settled"]
        if marked > want:
            conv.fail("%s: %d node(s) marked in transition, not %d" % (what, marked, want), ctx)
        if marked == want and settled == want:
            print("OK: %s: %d marked in transition, %d settled"
                  % (what, marked, settled))
            return header
        if time.monotonic() > deadline:
            conv.fail("%s: %d of %d marked in transition, %d settled after %.0f s"
                      % (what, marked, want, settled, timeout), ctx)
        time.sleep(0.02)


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "--app":
        return app(*sys.argv[2:])
    if len(sys.argv) != 4:
        sys.exit(__doc__.rsplit("usage: ", 1)[1])
    shim, mock_core, solid = (os.path.abspath(p) for p in sys.argv[1:])
    rt = tempfile.mkdtemp(prefix="vitrin-a11y-silent.", dir="/tmp")
    os.chmod(rt, 0o700)
    ctx = {"rt": rt, "mirror": os.path.join(rt, "mirror"),
           "cmd": os.path.join(rt, "cmd"), "acks": os.path.join(rt, "acks")}
    os.mkfifo(ctx["cmd"], 0o600)
    open(ctx["acks"], "w").close()
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
    env.update(XDG_RUNTIME_DIR=rt, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
               WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1")
    argv = [mock_core, "--size", "640x480", "--run-ms", "600000", "--",
            shim, "--socket", "a11y-silent", "--a11y-mirror", ctx["mirror"], "--",
            sys.executable, os.path.abspath(__file__), "--app", solid, ctx["cmd"], ctx["acks"]]
    with open(os.path.join(rt, "core.log"), "wb") as out, \
            open(os.path.join(rt, "shim.log"), "wb") as err:
        core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)
    try:
        deadline = time.monotonic() + 30
        while conv.read_mirror(ctx["mirror"])[0] is None:
            if core.poll() is not None or time.monotonic() > deadline:
                conv.fail("the shim never pushed a mirror (no walk at surface map?)", ctx)
            time.sleep(0.05)
        conn = a11y_walk.connect("unix:path=%s" % os.path.join(rt, "a11y-bus"))
        header, walk = conv.converge(ctx, conn, "the initial walk")
        print("OK: the initial walk converged (%d nodes)" % len(walk))
        state = {}
        for verb, what, drops in (("swap", "a button replaced at its index", 1),
                                  ("swap", "the same, back", 1),
                                  ("embed", "an embedded child, and a label and a "
                                   "description under its sibling, unannounced", 2)):
            before, pre = walk, header
            send(ctx, verb, state)
            if a11y_walk.walk(conn) == before:
                conv.fail("%s changed nothing a fresh walk can see" % what, ctx)
            header, walk = conv.converge(ctx, conn, what)
            got = header["silent_drops"] - pre["silent_drops"]
            if got != drops:
                conv.fail("%s: %d silent drop(s) counted, not %d" % (what, got, drops), ctx)
            print("OK: %s: converged, %d silent drop(s) (rechecks=%d)"
                  % (what, got, header["rechecks"]))

        # MOVED WITHOUT A WORD: the three buttons answer a new place and
        # nothing is sent; only a relayout sweep can see it.
        for what in ("three buttons moved, unannounced", "the same, again"):
            before, pre = walk, header
            send(ctx, "move", state)
            if a11y_walk.walk(conn) == before:
                conv.fail("%s changed nothing a fresh walk can see" % what, ctx)
            header, walk = conv.converge(ctx, conn, what)
            # Converging is the proof. The count is a floor: a late re-read
            # still owed by the button the last swap added can see its move
            # before a sweep does (it did in CI), and that read is no sweep's.
            got = header["moved"] - pre["moved"]
            if not 1 <= got <= 3:
                conv.fail("%s: sweeps found %d node(s) moved, not 1 to 3" % (what, got), ctx)
            print("OK: %s: converged, %d moved (relayouts=%d)"
                  % (what, got, header["relayouts"]))
            # IN TRANSITION (a11y.h): the sweep that found the buttons moved
            # marked each in transition, and the settle clock's sweeps found
            # each still VITRIN_A11Y_SETTLE_READS times in a row and cleared
            # it. A mark that outlived the move would never settle here.
            # Only a sweep marks, so the late re-read above that wins a move
            # leaves it unmarked too: wait for as many marks as sweeps found
            # moves (`got`), not for 3.
            header = settle(ctx, pre, got, what)

        # FOCUS LEFT WITHOUT A WORD: one node is focused in a fresh walk after
        # each of these and of the one at the end, and the mirror has to hold
        # no other.
        def focus(verb, what, timeout=10.0):
            send(ctx, verb, state)
            header, _ = conv.converge(ctx, conn, what, timeout)
            print("OK: %s: converged" % what)
            return header

        def focused():
            _, mirror = conv.read_mirror(ctx["mirror"])
            words = [re.search(rb" states=([0-9a-f]{8})", line) for line in mirror]
            return sum(1 for w in words if w and int(w[1], 16) & FOCUSED)

        focus("focus", "a button focused")
        focus("focus", "the next one focused, the first saying nothing")

        # While the app has not said that the focus left the first, the core
        # must hold both as focused, and so type into neither. The first alone
        # would take a text that the app gives to the second.
        send(ctx, "hold", state)
        deadline = time.monotonic() + 5
        while focused() != 2:
            if time.monotonic() > deadline:
                conv.fail("%d node(s) focused while the app has not answered for the one "
                          "the focus left, not 2" % focused(), ctx)
            time.sleep(0.02)
        print("OK: both focused until the app answers for the first")
        focus("answer", "the app's late answer")

        # A sweep that finds nothing moved changes nothing and costs no push.
        # The dump is written at a push and only then, so an unchanged file
        # over 2 s of the app's frames is that.
        with open(ctx["mirror"], "rb") as f:
            still = f.read()
        time.sleep(2.0)
        with open(ctx["mirror"], "rb") as f:
            if f.read() != still:
                conv.fail("the tree was pushed again with nothing changed", ctx)
        print("OK: 2 s with nothing moved: no push")
        header = focus("arrive", "a field added with the focus in it")

        # TEXT IN THE CHILDREN.
        focus("retext", "an item with its text in a child")
        focus("retext", "another text in it, announced as another child only")

        # STATES OF WHAT MOVED: every row moves, and only the ones that were or
        # are in the window are asked for their states, twice each.
        focus("fill", "a list of %d rows" % ROWS, timeout=30.0)
        time.sleep(1.0)  # the late re-read of the new rows
        pre, _ = conv.converge(ctx, conn, "the same, at rest")
        focus("scroll", "a scroll that says nothing, its rows' visibility neither", timeout=30.0)
        header = settle(ctx, pre, ROWS, "the scroll")
        header, _ = conv.converge(ctx, conn, "the same, at rest")
        cost, shown = header["restates"] - pre["restates"], VIEW_H // ROW_H
        if not 2 * shown <= cost <= 4 * (shown + 1):
            conv.fail("%d rows moved, %d of them into the window: %d reads of states"
                      % (ROWS, shown, cost), ctx)
        print("OK: %d rows moved, %d reads of their states" % (ROWS, cost))
        focus("clear", "the list gone")

        # The work a crowd makes grows with the crowd and not with its square:
        # one read for each other focused node at each gain would be 44,850.
        pre = header["refetches"] + header["rechecks"]
        header = focus("crowd", "%d nodes that all say they are focused" % CROWD)
        cost = header["refetches"] + header["rechecks"] - pre
        if cost > 20 * CROWD:
            conv.fail("%d focused nodes cost %d re-reads" % (CROWD, cost), ctx)
        print("OK: %d re-reads for them" % cost)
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
