# SPDX-License-Identifier: MPL-2.0
"""A GTK 4 app with a list longer than its window (P2.3.9, issue #409).

Sixty buttons in a GtkScrolledWindow, between a label above it and a button
below it, all of them GTK 4's own widgets. Every row is in the accessible tree
from the start, with bounds, whether it is on screen or not. GTK 4 answers
AT-SPI's Component.ScrollTo with NotSupported, so the wheel is the only way an
agent brings a far row into view.

The label is the app's own receipt: `pressed: <name>` for the last button
clicked, so a test reads which one took the click from the app and not from
where it aimed. The button below the list is what a click meant for a row
hidden under the list's lower edge would land on.

With `--deaf` the list takes no wheel and no scroll of any kind: an app that
answers neither way of bringing a node into view.
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk  # noqa: E402

ROWS = 60
DEAF = "--deaf" in sys.argv


def build(app):
    win = Gtk.ApplicationWindow(application=app, title="Vitrin list")
    outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    receipt = Gtk.Label(label="pressed: nothing")

    def button(name):
        b = Gtk.Button(label=name)
        b.connect("clicked", lambda _b: receipt.set_label("pressed: %s" % name))
        return b

    rows = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    for n in range(1, ROWS + 1):
        rows.append(button("Row %d" % n))
    scrolled = Gtk.ScrolledWindow(vexpand=True, child=rows)
    if DEAF:
        # EXTERNAL: the content may be larger, and nothing here scrolls it.
        scrolled.set_policy(Gtk.PolicyType.EXTERNAL, Gtk.PolicyType.EXTERNAL)
        for c in list(scrolled.observe_controllers()):
            if isinstance(c, Gtk.EventControllerScroll):
                c.set_flags(Gtk.EventControllerScrollFlags.NONE)
    outer.append(receipt)
    outer.append(scrolled)
    outer.append(button("Below the list"))
    win.set_child(outer)
    win.present()


# NON_UNIQUE: the realm has no session bus to register a name on.
app = Gtk.Application(application_id="org.vitrin.A11yGtk4Scroll",
                      flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", build)
sys.exit(app.run([sys.argv[0]]))
