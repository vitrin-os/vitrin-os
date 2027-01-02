# SPDX-License-Identifier: MPL-2.0
"""How many rows a list has, and what the shim left out (a11y.h, HOW MANY ROWS
and A VERY LARGE LIST; P2.1.12, #414). COMPONENT TEST.

The app is a11y_silent.py's replay with lists in place of the chrome, each one
saying of its rows what a toolkit was measured to say:

  virtual   20 of 500 rows, each with its posinset and the setsize (GTK 4);
  web       the same, and child-item-count=500 on the list (Firefox, when the
            page declares it). For the first OWN_COUNT_S it answers with the
            browser's own count, 1 to 20 of 20, and says nothing when that
            changes. "still" is another one, that comes when the app has stopped
            drawing;
  whole     5 of 5 rows;
  plain     5 rows of a web page that declares nothing, where the browser puts
            the number of elements that are there in the same places;
  silent    5 rows, and not a word about them (GTK 3, GTK 4.18, Qt);
  table     4 rows and their cells, and a Table of 60 rows;
  chat      20 of 25 rows of a web page, with 10 headings between them, so that
            it has more children than the page says it has rows;
  loading   10 rows of a web page that says 10 on each, and nothing on the list,
            as Chromium does and Firefox where the list starts with a heading;
  big       150 rows, all there: more than the shim reads in one call.

What the shim pushes is read as an agent reads it, with the SDK's decoder
(sdk/python). The mirror is compared with a fresh walk as in a11y_silent.py.

THE SHIM IS BUILT FOR THIS TEST, from the same sources with three bounds lowered
(meson.build): 64 rows to a part, not 4096; 400 nodes to the mirror, not 65,536;
and 20 levels, not 256. At the real ones the app would have to answer half a
million calls.

Not gate evidence: the app is repo-authored and the core is a mock (CLAUDE.md).

usage: a11y_rows.py SHIM MOCK_CORE SOLID_CLIENT
"""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import warnings

import a11y_silent as silent  # SKIPs (77) where python3-gi is missing
import a11y_converge as conv
import a11y_walk
from gi.repository import GLib

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                "..", "..", "sdk", "python", "src"))
from vitrin_os import PartialSearch, decode_tree  # noqa: E402

MAX_NODES, MAX_DEPTH = 400, 20  # meson.build's, for this test's shim
FLOOD = 500
#: Shorter than the late re-read's 500 ms, which finds the change in an app that
#: draws nothing more.
OWN_COUNT_S = 0.4
ALERT = 2
LIST, LIST_ITEM, TABLE, CELL, ROW, HEADING, SECTION = 31, 32, 55, 56, 90, 83, 85


class Lists(silent.App):
    VERBS = ("surface_pid", "still", "grow", "scroll", "load", "delete", "scramble", "nest",
             "flood", "last", "drain", "ebb")

    def build(self, frame):
        self.frame = frame
        self.lists = {}
        self.asked_at, self.first_asked = set(), {}
        self.listing("virtual", 20, first=101, total=500)
        self.listing("web", 20, first=101, total=500, tag=True, items=500)
        self.listing("whole", 5, total=5)
        self.listing("plain", 5, total=5, tag=True, items=5)
        self.headings("plain", 2)
        self.listing("silent", 5)
        self.table = self.add(frame, "table", TABLE, "table", n_rows=60)
        for i in range(4):
            row = self.add(self.table, None, ROW, "table %d" % i)
            self.add(row, None, CELL, "left")
            self.add(row, None, CELL, "right")
        self.listing("chat", 20, total=25, tag=True)
        self.headings("chat", 10)
        self.listing("loading", 10, total=10, tag=True)
        self.listing("big", 151, total=150)  # call() leaves 150
        for name, role in (("Required", "alert"), ("Sure?", "alertdialog"), ("Saved", None)):
            self.add(frame, None, ALERT, name, attrs={"xml-roles": role} if role else {})
        self.late_alert = self.add(frame, None, ALERT, "Late")

    def listing(self, name, rows, first=1, total=None, tag=False, items=None):
        attrs = {"tag": "ul"} if tag else {}
        if items is not None:
            attrs["child-item-count"] = str(items)
        self.lists[name] = self.add(self.frame, name, LIST, name, attrs=attrs)
        for i in range(first, first + rows):
            self.row(name, i, total, tag)
        return self.lists[name]

    def headings(self, name, n):
        for i in range(n):
            self.add(self.lists[name], None, HEADING, "", attrs={"tag": "h3"}, at=2 * i)

    def rows_of(self, name):
        return [self.nodes[k] for k in self.nodes[self.lists[name]]["kids"]
                if self.nodes[k]["role"] == LIST_ITEM]

    def row(self, name, i, total=None, tag=False, at=None):
        attrs = {"tag": "li"} if tag else {}
        if total is not None:
            attrs.update(posinset=str(i), setsize=str(total))
        return self.add(self.lists[name], None, LIST_ITEM, "%s %d" % (name, i), attrs=attrs, at=at)

    def told(self, parent, kind, index, path):
        self.emit(parent, "ChildrenChanged", kind, index, 0, GLib.Variant("(so)", (self.me, path)))

    def lose(self, name, index):
        """Drop a row, and say so."""
        path = self.nodes[self.lists[name]]["kids"][index]
        self.forget(path)
        self.told(self.lists[name], "remove", index, path)

    def call(self, conn, sender, path, iface, method, params, inv):
        if method == "GetChildren" and len(self.nodes[path]["kids"]) >= 100:
            self.say("children %s %s\n" % (path, sender))
        if method == "GetAttributes" and self.nodes[path]["role"] not in (LIST, LIST_ITEM, TABLE, ROW, ALERT):
            self.say("attributes %s %s\n" % (path, sender))
        if method == "GetAttributes" and path == self.late_alert:
            super().call(conn, sender, path, iface, method, params, inv)
            self.nodes[path]["attrs"] = {"xml-roles": "alert"}  # and no signal
            return
        if method == "GetChildAtIndex" and path == self.lists["big"]:
            # The list changes while it is being read, before the row that is
            # read next and after it.
            index = params.unpack()[0]
            if index == 70 and 70 not in self.asked_at:
                self.lose("big", 3)
                self.told(path, "add", 10, self.row("big", 152, 150, at=10))
                self.told(path, "add", 140, self.row("big", 153, 150, at=140))
            if index == 110 and 110 not in self.asked_at:
                # By themselves: an add makes the shim ask for the count again.
                self.lose("big", 5)
                self.lose("big", 120)
            self.asked_at.add(index)
        for name in ("web", "still"):
            top = self.lists.get(name)
            kids = self.nodes[top]["kids"] if top else []
            if method != "GetAttributes" or path not in [top, *kids]:
                continue
            now = time.monotonic()
            if now - self.first_asked.setdefault(path, now) < OWN_COUNT_S:
                attrs = {"tag": "ul", "child-item-count": "20"} if path == top else \
                    {"tag": "li", "posinset": str(kids.index(path) + 1), "setsize": "20"}
                inv.return_value(GLib.Variant("(a{ss})", (attrs,)))
                return
        super().call(conn, sender, path, iface, method, params, inv)

    def surface_pid(self):
        """Say which process draws, for the driver to stop."""
        self.say("surface %d\n" % self.surface.pid)

    def still(self):
        """One more virtualized list, in an app that draws nothing more."""
        self.told(self.frame, "add", len(self.nodes[self.frame]["kids"]) - 1,
                  self.listing("still", 20, first=101, total=500, tag=True, items=500))

    def grow(self):
        """More rows than before, and nothing says so."""
        for k in self.nodes[self.lists["virtual"]]["kids"] + self.nodes[self.lists["web"]]["kids"]:
            self.nodes[k]["attrs"]["setsize"] = "600"
        self.nodes[self.lists["web"]]["attrs"]["child-item-count"] = "600"
        self.nodes[self.table]["n_rows"] = 61

    def scroll(self):
        """Rows 6 to 25 are drawn into the elements of 1 to 20, which keep their
        names here: a page's new ones are announced, and no test of this."""
        for i, row in enumerate(self.rows_of("chat"), 6):
            row["attrs"]["posinset"] = str(i)

    def load(self):
        """The page learns how many rows there are."""
        for row in self.rows_of("loading"):
            row["attrs"]["setsize"] = "500"

    def delete(self):
        """A row goes from a page that declares nothing, and is announced. The
        browser counts the rest again."""
        self.lose("plain", 1)
        for i, row in enumerate(self.rows_of("plain"), 1):
            row["attrs"].update(posinset=str(i), setsize="4")
        self.nodes[self.lists["plain"]]["attrs"]["child-item-count"] = "4"

    def scramble(self):
        """A row moves without a word, and the next signal does not fit."""
        kids = self.nodes[self.lists["big"]]["kids"]
        kids.insert(5, kids.pop(100))
        self.lose("big", 50)

    def nest(self):
        """More levels than the mirror has."""
        top = node = self.add(self.frame, None, SECTION, "level 0")
        for i in range(1, MAX_DEPTH + 5):
            node = self.add(node, None, SECTION, "level %d" % i)
        self.told(self.frame, "add", len(self.nodes[self.frame]["kids"]) - 1, top)

    def flood(self, name="flood", rows=FLOOD):
        """A list with more rows than the mirror has room for."""
        self.told(self.frame, "add", len(self.nodes[self.frame]["kids"]) - 1,
                  self.listing(name, rows))

    def last(self):
        """One more, when there is no room at all."""
        self.flood("last", 30)

    def drain(self, name="big"):
        """A list goes, and leaves room."""
        index = self.nodes[self.frame]["kids"].index(self.lists[name])
        self.forget(self.lists[name])
        self.told(self.frame, "remove", index, self.lists[name])

    def ebb(self):
        self.drain("flood")


def app(client, cmd_path, acks_path):
    def say(line):
        with open(acks_path, "a") as f:
            f.write(line)

    Lists.say = staticmethod(say)
    silent.app(client, cmd_path, acks_path, cls=Lists)


def pushed(ctx):
    """The last tree the shim pushed, as an agent sees it; None before one."""
    try:
        with open(ctx["tree"], "rb") as f:
            return decode_tree(f.read())
    except FileNotFoundError:
        return None


def rows(tree, name):
    """What the tree says of a list: "20 of 500 partial"."""
    found = [n for n in tree if n.name == name and n.rows is not None]
    return "%s %s" % (found[0].rows, found[0].rows.state) if found else None


def until(ctx, what, want, timeout=15.0):
    """Wait for a pushed tree of which every list says what `want` has."""
    deadline = time.monotonic() + timeout
    while True:
        tree = pushed(ctx)
        said = {name: rows(tree, name) for name in want} if tree else None
        if said == want:
            print("OK: %s: %s" % (what, ", ".join("%s %s" % kv for kv in want.items())))
            return tree
        if time.monotonic() > deadline:
            conv.fail("%s: the tree says %s, not %s" % (what, said, want), ctx)
        time.sleep(0.02)


def placed(ctx, name, place, timeout=15.0):
    """Wait until the row `name` is at `place` in its list."""
    deadline = time.monotonic() + timeout
    while (at := pushed(ctx).find(name=name).position_in_set) != place:
        if time.monotonic() > deadline:
            conv.fail("%s is at place %s, not %d" % (name, at, place), ctx)
        time.sleep(0.02)


def pushes(ctx):
    """The node count of every tree pushed so far."""
    with open(os.path.join(ctx["rt"], "core.log"), "rb") as f:
        text = f.read().decode("utf-8", "replace")
    return [int(line.split(" nodes=")[1].split()[0])
            for line in text.splitlines(True) if line.startswith("EV push_tree ") and line[-1] == "\n"]


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "--app":
        return app(*sys.argv[2:])
    if len(sys.argv) != 4:
        sys.exit(__doc__.rsplit("usage: ", 1)[1])
    shim, mock_core, solid = (os.path.abspath(p) for p in sys.argv[1:])
    rt = tempfile.mkdtemp(prefix="vitrin-a11y-rows.", dir="/tmp")
    os.chmod(rt, 0o700)
    ctx = {"rt": rt, "mirror": os.path.join(rt, "mirror"), "tree": os.path.join(rt, "tree"),
           "cmd": os.path.join(rt, "cmd"), "acks": os.path.join(rt, "acks")}
    os.mkfifo(ctx["cmd"], 0o600)
    open(ctx["acks"], "w").close()
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
    env.update(XDG_RUNTIME_DIR=rt, WLR_BACKENDS="headless", WLR_RENDERER="pixman",
               WLR_RENDERER_ALLOW_SOFTWARE="1", WLR_LIBINPUT_NO_DEVICES="1")
    argv = [mock_core, "--size", "640x480", "--run-ms", "600000", "--tree-out", ctx["tree"], "--",
            shim, "--socket", "a11y-rows", "--a11y-mirror", ctx["mirror"], "--",
            sys.executable, os.path.abspath(__file__), "--app", solid, ctx["cmd"], ctx["acks"]]
    with open(os.path.join(rt, "core.log"), "wb") as out, \
            open(os.path.join(rt, "shim.log"), "wb") as err:
        core = subprocess.Popen(argv, env=env, stdout=out, stderr=err)
    try:
        want = {"virtual": "20 of 500 partial", "web": "20 of 500 partial",
                "whole": "5 of 5 complete", "plain": "5 of unknown unknown",
                "silent": "5 of unknown unknown", "table": "4 of 60 partial",
                "chat": "20 of 25 partial", "loading": "10 of unknown unknown",
                "big": "150 of 150 complete"}
        tree = until(ctx, "at rest", want, timeout=40.0)
        for name in ("virtual 101", "web 101"):
            placed(ctx, name, 100)
        if [n.name for n in tree.partial] != ["virtual", "web", "table", "chat"]:
            conv.fail("the partial lists are %s" % (tree.partial,), ctx)
        with warnings.catch_warnings(record=True) as said:
            warnings.simplefilter("always")
            missing = tree.find(name="virtual 7")
        if missing is not None or [w.category for w in said] != [PartialSearch]:
            conv.fail("a row that is not drawn: found %s, warned %s" % (missing, said), ctx)
        print("OK: find(name='virtual 7'): None, and %s" % said[0].message)

        # AT-SPI's one role for an alert and an alertdialog, told apart by what the
        # page wrote. The first tree with them has them right: a push waits.
        alerts = {name: tree.find(name=name).role.name for name in ("Required", "Sure?", "Saved")}
        if alerts != {"Required": "ALERT", "Sure?": "ALERT_DIALOG", "Saved": "ALERT_DIALOG"}:
            conv.fail("the alerts are %s" % alerts, ctx)
        # Firefox's first answer for a new alert has no `xml-roles` yet.
        deadline = time.monotonic() + 15.0
        while (late := pushed(ctx).find(name="Late").role.name) != "ALERT":
            if time.monotonic() > deadline:
                conv.fail("an alert that said so late is still %s" % late, ctx)
            time.sleep(0.02)
        print("OK: a page's alert is an alert, and an alertdialog is not")

        # The very large list changed while it was read (Lists.call), and must
        # still be the app's, row for row.
        conn = a11y_walk.connect("unix:path=%s" % os.path.join(rt, "a11y-bus"))
        conv.converge(ctx, conn, "a list read in parts")
        print("OK: a list read in parts, and changed meanwhile, is the app's own")

        # An app that stops drawing: no frame, and so no relayout sweep, comes to
        # correct what it first said of its rows.
        state = {}
        silent.send(ctx, "surface_pid", state)
        with open(ctx["acks"]) as f:
            surface = next(int(line.split()[1]) for line in f if line.startswith("surface "))
        os.kill(surface, signal.SIGSTOP)
        try:
            time.sleep(1.0)  # past the sweeps of its last frames (500 ms at most)
            silent.send(ctx, "still", state)
            until(ctx, "an app that has stopped drawing", {"still": "20 of 500 partial"})
            placed(ctx, "still 101", 100)
        finally:
            os.kill(surface, signal.SIGCONT)

        silent.send(ctx, "grow", state)
        until(ctx, "totals that grew without a signal",
              {"virtual": "20 of 600 partial", "web": "20 of 600 partial",
               "table": "4 of 61 partial"})

        before, seen = pushes(ctx)[-1], len(pushes(ctx))
        silent.send(ctx, "scramble", state)
        conv.converge(ctx, conn, "a list read again")
        until(ctx, "a list read again", {"big": "149 of 150 partial"})
        short = [n for n in pushes(ctx)[seen:] if n < before - 1]
        if short:
            conv.fail("a list read again was pushed cut short: %s nodes, not %d"
                      % (short, before - 1), ctx)

        # A web page's list, whose rows say what the browser or the page does. No
        # comparison with a walk after this: what is never sent is not kept fresh.
        silent.send(ctx, "scroll", state)
        placed(ctx, "chat 1", 5)
        placed(ctx, "chat 20", 24)
        print("OK: rows drawn into the same elements have their new places")
        silent.send(ctx, "load", state)
        until(ctx, "a total that came late", {"loading": "10 of 500 partial"})
        silent.send(ctx, "delete", state)
        # From the first tree on: the browser's old count is over the rows left.
        deadline = time.monotonic() + 1.0
        while time.monotonic() < deadline:
            if (said := rows(pushed(ctx), "plain")) not in ("5 of unknown unknown",
                                                            "4 of unknown unknown"):
                conv.fail("a page that declares nothing: %s" % said, ctx)
            time.sleep(0.002)
        until(ctx, "a row fewer", {"plain": "4 of unknown unknown"})

        # Past the mirror's depth, the last level that is there says that it is.
        silent.send(ctx, "nest", state)
        deadline = time.monotonic() + 15.0
        while True:
            tree = pushed(ctx)
            if [n.children_omitted for n in tree.partial if "level" in (n.name or "")] == [1]:
                break
            if time.monotonic() > deadline:
                conv.fail("the levels left out are not marked: %s" % (tree.partial,), ctx)
            time.sleep(0.02)
        print("OK: more levels than the mirror has: %s" % (tree.partial[-1],))

        # Past its nodes: what is there, and how much is not.
        silent.send(ctx, "flood", state)
        room = MAX_NODES - len(tree) - 1
        tree = until(ctx, "more rows than the mirror has room for",
                     {"flood": "%d of unknown partial" % room})
        cut = tree.find("list", "flood")
        if len(tree) != MAX_NODES or cut.children_omitted != FLOOD - room or cut not in tree.partial:
            conv.fail("%d nodes, and %d rows left out, not %d"
                      % (len(tree), cut.children_omitted, FLOOD - room), ctx)
        silent.send(ctx, "last", state)
        until(ctx, "no room at all", {"last": None})

        # Room again: the rows that were left out are read, and none is skipped.
        silent.send(ctx, "drain", state)
        deadline = time.monotonic() + 15.0
        while True:
            tree = pushed(ctx)
            cut = tree.find("list", "flood")
            names = [n.name for n in tree.children(cut)]
            if len(tree) == MAX_NODES and len(names) > room + 100 and \
                    len(names) + cut.children_omitted == FLOOD and \
                    names == ["flood %d" % i for i in range(1, len(names) + 1)]:
                break
            if time.monotonic() > deadline:
                conv.fail("room again: %d nodes, %s, %d left out"
                          % (len(tree), names, cut.children_omitted), ctx)
            time.sleep(0.02)
        print("OK: room again: %d rows of the list, and none skipped" % len(names))
        silent.send(ctx, "ebb", state)
        tree = until(ctx, "room for all", {"flood": None, "last": "30 of unknown unknown"})
        if any(n.name in ("last", "Replay") for n in tree.partial):
            conv.fail("what had no room is still marked: %s" % (tree.partial,), ctx)

        # No call that makes the app name every row at once, and none for the
        # attributes of a node that is no list, no row and no alert.
        with open(ctx["acks"]) as f:
            asked = [line.split() for line in f if line.startswith(("children ", "attributes "))]
        for what, path, sender in asked:
            if sender != conn.get_unique_name():
                conv.fail("the shim asked %s for its %s" % (path, what), ctx)
        print("OK: no very large list was asked for all of its rows at once, and only lists, "
              "rows and alerts for their attributes")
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
