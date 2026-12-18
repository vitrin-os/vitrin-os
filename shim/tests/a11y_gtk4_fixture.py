# SPDX-License-Identifier: MPL-2.0
"""A GTK 4 app for the collector's GTK 4 convergence test (P2.1.4, #326).

A COMPONENT-TEST INSTRUMENT, NEVER GATE EVIDENCE (tests/a11y_fixture.c says
why). GTK 4 speaks AT-SPI itself, with no ATK bridge, and this app exists for
two things a11y.h records about meeting it: GTK 4 lists its window under its
root only once the registry has answered its Embed, and announces nothing
when it starts to; and one box of WIDE labels asks the collector for six
reads a label in one go, past the bus daemon's 128 pending replies. Nothing
in it changes after it maps, so the test compares one settled tree.
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk  # noqa: E402

WIDE = 40


def build(app):
    win = Gtk.ApplicationWindow(application=app, title="vitrin a11y gtk4 fixture")
    outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
    entry = Gtk.Entry()
    entry.set_text("entry")
    outer.append(entry)
    outer.append(Gtk.CheckButton(label="check"))
    wide = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
    for k in range(WIDE):
        wide.append(Gtk.Label(label="label-%d" % k))
    outer.append(wide)
    win.set_child(outer)
    win.present()


# NON_UNIQUE: the realm has no session bus to register a name on.
app = Gtk.Application(application_id="org.vitrin.A11yGtk4Fixture",
                      flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", build)
sys.exit(app.run([sys.argv[0]]))
