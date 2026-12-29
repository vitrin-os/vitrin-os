# SPDX-License-Identifier: MPL-2.0
"""A GTK 4 app with a virtualized list (P2.2.11, issue #415).

Five hundred rows in a Gtk.ListView, GTK 4's own virtualized list: it makes
widgets for the rows near the view and hands them on to other rows when the
list is scrolled. So the accessible tree holds some thirty of them, and from
GTK 4.22 on each says which row it is and how many there are.

The label is the app's own receipt: `pressed: <name>` for the last row clicked,
so a test reads which one took the click from the app and not from where it
aimed. The button below the list is what a click meant for a row hidden under
the list's lower edge would land on.

With `--deaf` the list takes no wheel: no walk can read more than what is there.
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk  # noqa: E402

ROWS = 500
DEAF = "--deaf" in sys.argv


def build(app):
    win = Gtk.ApplicationWindow(application=app, title="Vitrin rows")
    outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    receipt = Gtk.Label(label="pressed: nothing")

    names = Gtk.StringList.new(["Row %d" % (n + 1) for n in range(ROWS)])
    factory = Gtk.SignalListItemFactory()
    factory.connect("setup", lambda _f, item: item.set_child(Gtk.Label(xalign=0)))
    factory.connect("bind", lambda _f, item: item.get_child().set_label(
        item.get_item().get_string()))
    rows = Gtk.ListView(model=Gtk.NoSelection(model=names), factory=factory,
                        single_click_activate=True)
    rows.connect("activate", lambda _l, at: receipt.set_label(
        "pressed: %s" % names.get_string(at)))

    scrolled = Gtk.ScrolledWindow(vexpand=True, child=rows)
    if DEAF:
        for c in list(scrolled.observe_controllers()):
            if isinstance(c, Gtk.EventControllerScroll):
                c.set_flags(Gtk.EventControllerScrollFlags.NONE)
    below = Gtk.Button(label="Below the list")
    below.connect("clicked", lambda _b: receipt.set_label("pressed: Below the list"))
    outer.append(receipt)
    outer.append(scrolled)
    outer.append(below)
    win.set_child(outer)
    win.present()


# NON_UNIQUE: the realm has no session bus to register a name on.
app = Gtk.Application(application_id="org.vitrin.A11yGtk4List",
                      flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", build)
sys.exit(app.run([sys.argv[0]]))
