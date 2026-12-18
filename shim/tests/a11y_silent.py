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

This script's app (`--app`, run by the shim as its app) is a minimal AT-SPI
app written here, on GDBus. It exports a small tree shaped like that chrome,
embeds it in the shim's registry, maps a Wayland surface (solid-client) so
the collector walks it, and replays the three traces on command, sending
nothing else. The driver checks after each one that the shim's mirror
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

INTROSPECTION = Gio.DBusNodeInfo.new_for_xml("""<node>
<interface name="org.a11y.atspi.Accessible">
  <method name="GetRole"><arg direction="out" type="u"/></method>
  <method name="GetState"><arg direction="out" type="au"/></method>
  <method name="GetInterfaces"><arg direction="out" type="as"/></method>
  <method name="GetChildren"><arg direction="out" type="a(so)"/></method>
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
</node>""")
ACCESSIBLE, TEXT = INTROSPECTION.interfaces


class App:
    """The replayed chrome: a toolbar of buttons and a hypertext box."""

    def __init__(self, conn):
        self.conn = conn
        self.me = conn.get_unique_name()
        self.nodes = {}
        self.regs = {}
        self.serial = 0
        root = self.add(None, "root", 75, "replay")
        frame = self.add(root, None, 23, "Replay")
        self.bar = self.add(frame, None, 63, "Navigation")
        for name in ("Back", "Reload", "Extensions"):
            self.add(self.bar, None, 43, name)
        self.box = self.add(frame, None, 39, "", text=OBJ * 3)
        self.add(self.box, None, 43, "")
        self.site = self.add(self.box, None, 43, "View site information")
        self.icon = self.add(self.site, None, 27, "", desc="Connection is not secure")
        self.add(self.site, None, 29, "Not Secure")
        self.add(self.box, None, 43, "Bookmark this page")

    def add(self, parent, name, role, label, text=None, desc=""):
        if name is None:
            self.serial += 1
            name = str(self.serial)
        path = PREFIX + name
        self.nodes[path] = {"role": role, "name": label, "desc": desc, "text": text,
                            "kids": [], "parent": parent}
        if parent is not None:
            self.nodes[parent]["kids"].append(path)
        ids = [self.conn.register_object(path, ACCESSIBLE, self.call, self.prop, None)]
        if text is not None:
            ids.append(self.conn.register_object(path, TEXT, self.call, None, None))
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
            inv.return_value(GLib.Variant("(au)", ([0x43080100, 0],)))
        elif method == "GetInterfaces":
            ifaces = ["org.a11y.atspi.Accessible"]
            if n["text"] is not None:
                ifaces.append("org.a11y.atspi.Text")
            inv.return_value(GLib.Variant("(as)", (ifaces,)))
        elif method == "GetChildren":
            inv.return_value(GLib.Variant("(a(so))", ([(self.me, k) for k in n["kids"]],)))
        elif method == "GetText":
            inv.return_value(GLib.Variant("(s)", (n["text"],)))
        else:
            inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)

    def prop(self, conn, sender, path, iface, prop):
        n = self.nodes[path]
        if prop == "Name":
            return GLib.Variant("s", n["name"])
        if prop == "Description":
            return GLib.Variant("s", n["desc"])
        parent = n["parent"] or "/org/a11y/atspi/null"
        return GLib.Variant("(so)", (self.me, parent))

    def emit(self, path, member, kind, d1, d2, any_data):
        self.conn.emit_signal(None, path, "org.a11y.atspi.Event.Object", member,
                              GLib.Variant("(siiva{sv})", (kind, d1, d2, any_data, {})))

    def swap(self):
        """The toolbar's second button is replaced at its index (trace 1)."""
        old = self.nodes[self.bar]["kids"][1]
        label = "Stop" if self.nodes[old]["name"] == "Reload" else "Reload"
        self.forget(old)
        new = self.add(self.bar, None, 43, label)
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


def app(solid, cmd_path, acks_path):
    conn = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    replay = App(conn)
    conn.call_sync("org.a11y.atspi.Registry", ROOT, "org.a11y.atspi.Socket", "Embed",
                   GLib.Variant("((so))", ((replay.me, ROOT),)), GLib.VariantType("((so))"),
                   Gio.DBusCallFlags.NONE, 5000, None)
    surface = subprocess.Popen([solid, "--run-ms", "600000"])
    loop = GLib.MainLoop()

    def run(line, n):
        verb = line.strip()
        ok = verb in ("swap", "embed")
        if ok:
            getattr(replay, verb)()
            conn.flush_sync(None)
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


def main():
    if len(sys.argv) == 5 and sys.argv[1] == "--app":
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
