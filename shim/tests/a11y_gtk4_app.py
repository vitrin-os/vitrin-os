# SPDX-License-Identifier: MPL-2.0
"""The GTK 4 app of the golden normalization fixtures (P2.1.5, issue #327).

The same form as shim/tests/firefox/pages/a11y-form.html, built from GTK 4's
own widgets, so the four fixtures name the same things through four
toolkits. Nothing in it changes over time, so a recording settles. GTK 4
speaks AT-SPI itself (no ATK bridge), which is what this fixture is for.

VITRIN_A11Y_TICK_MS=N makes the heading's text `tick <ms since the epoch>`
every N ms, as every column's app does under that variable: the coverage
matrix (tests/integration/test_semantic_coverage.py) reads the time back out
of the tree to measure how long a change takes to reach an agent. Unset,
nothing changes.

VITRIN_A11Y_NOTES=PATH puts the text of the file at PATH in "Notes", focuses
it, and applies each later change of the file as the edit it is: P2.2.9's
long texts (tests/integration/test_real_long_text.py). Unset, "Notes" says "a", "b".
"""
import os
import time

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk  # noqa: E402


def follow(buf, path):
    """Hold in `buf` what the file at `path` holds. A new text of the file is
    applied as one edit, from the first character that differs to the last."""
    held = [None]

    def look():
        with open(path, encoding="utf-8", newline="") as f:
            new = f.read()
        if new == held[0]:
            return True
        held[0] = new
        old = buf.get_text(*buf.get_bounds(), True)
        head = len(os.path.commonprefix((old, new)))
        room = min(len(old), len(new)) - head
        tail = len(os.path.commonprefix((old[::-1][:room], new[::-1][:room])))
        buf.delete(buf.get_iter_at_offset(head), buf.get_iter_at_offset(len(old) - tail))
        buf.insert(buf.get_iter_at_offset(head), new[head:len(new) - tail])
        return True

    look()
    GLib.timeout_add(100, look)


def row(box, label, widget, frame=None):
    h = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
    lab = Gtk.Label(label=label)
    lab.set_mnemonic_widget(widget)
    widget.update_relation([Gtk.AccessibleRelation.LABELLED_BY], [lab])
    h.append(lab)
    h.append(frame or widget)
    box.append(h)


def build(app):
    win = Gtk.ApplicationWindow(application=app, title="Vitrin form")
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
    head = Gtk.Label(label="Sign in")
    box.append(head)
    tick_ms = int(os.environ.get("VITRIN_A11Y_TICK_MS") or 0)
    if tick_ms > 0:
        GLib.timeout_add(tick_ms, lambda: head.set_label("tick %d" % (time.time_ns() // 1000000))
                         or True)
    box.append(Gtk.LinkButton(uri="https://example.invalid/help", label="Help"))
    user = Gtk.Entry(text="ayse")
    user.update_property([Gtk.AccessibleProperty.REQUIRED], [True])
    row(box, "User", user)
    row(box, "Password", Gtk.PasswordEntry(text="secret"))
    row(box, "Search", Gtk.SearchEntry())
    remember = Gtk.CheckButton(label="Remember me", active=True)
    box.append(remember)
    some = Gtk.CheckButton(label="Some", inconsistent=True)
    box.append(some)
    free = Gtk.CheckButton(label="Free", active=True)
    paid = Gtk.CheckButton(label="Paid", group=free)
    box.append(free)
    box.append(paid)
    country = Gtk.DropDown.new_from_strings(["TR", "DE"])
    country.set_selected(1)
    row(box, "Country", country)
    notes = Gtk.TextView()
    path = os.environ.get("VITRIN_A11Y_NOTES")
    if path:
        follow(notes.get_buffer(), path)
        row(box, "Notes", notes, Gtk.ScrolledWindow(child=notes, min_content_height=60,
                                                    hexpand=True))
    else:
        notes.get_buffer().set_text("a\nb")
        row(box, "Notes", notes)
    box.append(Gtk.ToggleButton(label="Bold", active=True))
    send = Gtk.Button(label="Send", sensitive=False)
    box.append(send)
    exp = Gtk.Expander(label="More", expanded=True)
    exp.set_child(Gtk.Label(label="Details text."))
    box.append(exp)
    win.set_child(box)
    win.present()
    if path:
        notes.grab_focus()


app = Gtk.Application(application_id="org.vitrin.A11yFixtureGtk4")
app.connect("activate", build)
app.run(None)
