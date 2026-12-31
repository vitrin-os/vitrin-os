# SPDX-License-Identifier: Apache-2.0
"""The semantic coverage matrix, generated rather than written (P2.1.8, #330).

E2.1's exit criterion asks for "a coverage matrix (checked cells, not prose)"
for five toolkits. This module is that matrix's only author. It boots each
column's app **in a realm** under the shipped `vitrind` and the real
`vitrin-shim`, reads the app's tree the way an agent does (the Python SDK's
`observe_tree`, over a real socket), measures a fixed capability axis, and
renders docs/book/src/semantic-coverage.md. Nothing on that page is typed by
hand: CI's `semantic-coverage` job regenerates it and diffs it against the
published copy, so any drift fails.

Two halves, so the lint runs everywhere and the measurement runs only where
its fixtures are:

* `PublishedPage` (always runs) is the lint. Every cell of the published page
  must be a measured number in one of the grammars `CELL_FORMS` names, or the
  literal `not tested [n]` whose reason is footnote n. Free prose in a cell
  fails it, and so does a missing column, a missing row or a hand edit to the
  generated header.
* `Regenerate` boots the five apps. It runs only when VITRIN_SEMANTIC_COVERAGE
  names the file to write (CI's `semantic-coverage` job sets it); otherwise it
  skips and says where the matrix is generated. It needs everything the
  toolkit fixtures need (shim/tests/toolkits/fetch.sh, its pinned image) plus
  the pinned Firefox ESR, and a missing or wrong fixture FAILS it: the
  generation never degrades a column to "not tested" (P2.1.11's criterion).

Run it by hand:
    VITRIN_C_SHIM_BIN=shim/build/vitrin-shim \\
    VITRIN_SEMANTIC_COVERAGE=docs/book/src/semantic-coverage.md \\
    PYTHONPATH=sdk/python/src python3 -m unittest test_semantic_coverage
from tests/integration/.

What a cell is, row by row (also rendered under the table, from DEFINITIONS):

* tree-present: the node count of the app's settled tree as `observe_tree`
  serves it. Settled: the same shape (node count, multiset of roles, count of
  named nodes) in SETTLED_LOOKS observations in a row, SETTLE_S apart. 0 means
  the agent got no tree within LIMIT_S.
* roles-mapped: nodes whose role is not `unknown`, over all nodes.
* names-present: nodes with a non-empty name, over all nodes.
* actionable nodes: nodes whose role is one of ACTIONABLE_ROLES.
* live-update latency: each app rewrites its heading to `tick <ms since the
  epoch>` every TICK_MS (VITRIN_A11Y_TICK_MS, or `?tick=` for the two
  browsers). The harness polls `observe_tree` every POLL_S and takes, for each
  of the first TICKS values it sees, the time it first saw it minus the time
  written into it. The cell is the median, rounded up to the next rung of
  LATENCY_LADDER_MS so that a regenerated page is byte-identical while the
  number underneath moves by milliseconds. Apps and harness read the same
  kernel clock: a realm has no time namespace.
* the last three (P2.3.10, #411) are about what is not on screen. They are
  measured in a second boot of each app, with a long text in its "Notes" and
  two lists of LIST_ROWS rows beside the form (VITRIN_A11Y_NOTES and
  VITRIN_A11Y_ROWS, or FAR_QUERY for the two browsers), so what the rows above
  measure stays the plain form. An app that does not scroll a row into view, or
  a list the SDK cannot read whole, gets the number that came out.

The apps are the toolkit fixtures' (shim/tests/toolkits/toolkits.pin), so a
column names software a reader can reproduce, plus the pinned Firefox ESR.
Each column's header carries its pinned version.
"""

from __future__ import annotations

import os
import pathlib
import re
import shutil
import signal
import statistics
import sys
import tempfile
import time
import unittest

from gtk4_realm import await_tree, pointer_acts
from harness import (  # noqa: E402
    IN_REALM_HOME,
    CoreFailed,
    REPO,
    IntegrationTest,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

from vitrin_os import RevealFailed, errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

SHIM_TESTS = REPO / "shim" / "tests"
PAGE = REPO / "docs" / "book" / "src" / "semantic-coverage.md"
FORM_PAGE = SHIM_TESTS / "firefox" / "pages" / "a11y-form.html"
FF_DIR = SHIM_TESTS / "firefox"
TOOLKITS_PIN = SHIM_TESTS / "toolkits" / "toolkits.pin"

REALM_SIZE = "1024x768"
#: Not a multiple of the tick: an app may drop the heading from its tree for a
#: moment while it rewrites it (Chromium does), and looks a whole number of
#: ticks apart could all land in that moment and settle one node short.
SETTLE_S = 3.2
SETTLED_LOOKS = 3
LIMIT_S = 150.0
POLL_S = 0.02
TICK_MS = 500
TICKS = 9
TICK_WINDOW_S = 30.0
#: Coarse on purpose: the page is diffed byte for byte, and a median that
#: moves by tens of milliseconds between runs must land on the same rung.
#: The first rung is far above CI's medians (at most 87 ms over 28 runs) and
#: above Firefox's on a machine loaded several times over (76 to 448 ms).
LATENCY_LADDER_MS = (500, 1000, 5000)
#: What the second boot's apps hold: a text of LINES lines, 60 bytes each, and
#: two lists of LIST_ROWS rows.
LINES = 7300
LIST_ROWS = 500
#: The rows the matrix reveals, each far from the one before.
FAR_ROWS = (450, 100, 350, 200, 500)
#: One reveal: the SDK waits a quarter of it for the app before it turns the
#: wheel, and Qt 6 then takes some ten turns, a page each, for a far row. And
#: one read of a whole list, 15 to 60 s on an idle machine.
REVEAL_S = 60.0
READ_S = 180.0
#: No change in the tree for this long: the window is laid out.
REST_S = 3.0
#: What a browser's form page is asked for, in the first boot and the second.
TICK_QUERY = f"?tick={TICK_MS}"
FAR_QUERY = f"?lines={LINES}&rows={LIST_ROWS}"
#: Boot attempts per app. Only a `helper_timeout` refusal is retried: the
#: core refuses a realm whose confinement helper takes over 250 ms, which a
#: loaded machine can cause, and the matrix measures trees, not spawn time.
BOOTS = 5

#: Roles an agent can act on: press, toggle, follow, type into or pick from.
ACTIONABLE_ROLES = frozenset({
    "button", "default_button", "check_box", "radio_button", "switch", "link",
    "text_input", "multiline_text_input", "search_input", "password_input",
    "email_input", "number_input", "phone_number_input", "url_input",
    "date_input", "date_time_input", "week_input", "month_input", "time_input",
    "combo_box", "editable_combo_box", "spin_button", "slider", "color_well",
    "menu_item", "menu_item_check_box", "menu_item_radio", "menu_list_option",
    "list_box_option", "tree_item", "tab", "disclosure_triangle",
})

#: The fixed capability axis, in page order: (row label, record key).
ROWS = (
    ("tree-present (nodes)", "nodes"),
    ("roles-mapped", "roles_mapped"),
    ("names-present", "names_present"),
    ("actionable nodes", "actionable"),
    ("live-update latency", "latency"),
    ("long text served whole", "long_text"),
    ("off-screen node revealed", "revealed"),
    ("virtualized list read whole", "listed"),
)

#: The columns, in page order: (key, the toolkit it stands for).
COLUMNS = (
    ("firefox", "Firefox ESR"),
    ("chromium", "Chromium"),
    ("gtk4", "GTK 4"),
    ("qt6", "Qt 6"),
    ("gpui", "AccessKit (GPUI)"),
)

#: Every form a cell may take. Anything else is prose, and the lint fails it.
CELL_FORMS = (
    re.compile(r"^\d+$"),                      # a count
    re.compile(r"^\d+/\d+$"),                  # a fraction, both terms shown
    re.compile(r"^\d+/\d+, \d+ by wheel$"),    # ... and how many took the wheel
    re.compile(r"^≤ \d+ ms$"),                 # a latency rung
    re.compile(r"^> \d+ ms$"),                 # past the top rung
    re.compile(r"^not tested \[\d+\]$"),       # a footnoted reason
)

DEFINITIONS = (
    ("tree-present (nodes)",
     "the node count of the app's settled tree as `observe_tree` serves it to an agent. "
     "Settled: the same node count, multiset of roles and count of named nodes in "
     f"{SETTLED_LOOKS} observations in a row, {SETTLE_S:g} s apart. 0: no tree within {LIMIT_S:g} s."),
    (
        "roles-mapped",
        "nodes whose role is not `unknown`, over all nodes. It counts that a role was "
        "given, not that it helps: 53 of Chromium's are `alert`, empty and `hidden`, which "
        "its toolbar's icons keep to announce from.",
    ),
    ("names-present", "nodes with a non-empty name, over all nodes."),
    ("actionable nodes",
     "nodes whose role is one of: " + ", ".join(f"`{r}`" for r in sorted(ACTIONABLE_ROLES))
     + "."),
    ("live-update latency",
     f"the app rewrites its heading to `tick <ms since the epoch>` every {TICK_MS} ms. "
     f"The harness polls `observe_tree` every {POLL_S * 1000:g} ms and, for each of the "
     f"first {TICKS} values it sees, subtracts the time written into it from the time it "
     "first saw it. The cell is the median, rounded up to the next of "
     + ", ".join(f"{m} ms" for m in LATENCY_LADDER_MS)
     + f"; `> {LATENCY_LADDER_MS[-1]} ms` when it is past the last, or when fewer than "
     f"{TICKS} values were measured within {TICK_WINDOW_S:g} s. The first value seen is "
     "not measured: it may have been written before the first poll."),
    ("long text served whole",
     f"the app holds a text of {LINES * 60} bytes in a multi-line field, and an agent reads "
     "it back in the SDK's pages (`Tree.text`). The cell is the bytes read back up to the "
     "first that differs, over the bytes the app holds. What is served past the text's end "
     "is not counted."),
    ("off-screen node revealed",
     f"in a list of {LIST_ROWS} rows that are all in the tree, `Grant.reveal` is called for "
     f"{len(FAR_ROWS)} rows, one after the other, each far out of view, with {REVEAL_S:g} s "
     "for each. The cell is the rows that came into view, over the rows asked for, and how "
     "many of those took the mouse wheel: the SDK asks the app first (`reveal_node`, AT-SPI's "
     "`ScrollTo`) and turns the wheel when the app does not do it. The wheel is counted from "
     "the flight recorder. `0 by wheel` with every row in view is an app that answers. In the "
     "Qt 6 and AccessKit apps, whose trees name no scrolling area, the list is over the middle "
     "of the window, where the SDK then turns the wheel."),
    ("virtualized list read whole",
     f"of a list of {LIST_ROWS} rows that has nodes only for the rows near the view, the rows "
     "`Grant.rows` returned with the right text at the right place, over all of them. For "
     "Qt 6 this is Qt Quick's `ListView`, in an app of its own: Qt Widgets' list, which the "
     "row above uses, has every row in its tree."),
)

HEADER = """<!-- GENERATED FILE -- DO NOT EDIT.

Produced by tests/integration/test_semantic_coverage.py, which boots each
column's app in a realm under the shipped vitrind and the real vitrin-shim and
measures the tree an agent gets. CI's semantic-coverage job regenerates this
page and diffs it, so a hand edit is a red build. Regenerate it with the
command in that module's docstring.
-->
"""

INTRO = """# Semantic coverage matrix

What an agent gets from each toolkit's accessibility tree through Vitrin: the
app runs in a realm, its tree crosses the shim's private accessibility bus,
the shim normalizes and pushes it, and the core serves it to an agent's
`observe_tree`. Every cell below was measured on that path, with no mock on
any seam, and every cell is a number or `not tested` with a footnoted reason.
The apps all show the same form (a heading, a link, text fields, check boxes,
radio buttons, a combo box, buttons, a list and a disclosure), pinned as
shim/tests/toolkits/toolkits.pin and shim/tests/firefox/firefox-esr.pin say.
The last three rows are about what is not on screen: they come from a second
run of each app, with a long text in the form and two long lists beside it.
"""


def read_pin(path: pathlib.Path) -> dict[str, str]:
    pin = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^([A-Z0-9_]+)=(\S*)\s*$", line)
        if m:
            pin[m.group(1)] = m.group(2)
    return pin


# -- the long text and the two lists --------------------------------------------


def document(lines: int = LINES) -> str:
    """60 bytes a line, two characters of them not ASCII. The form page writes
    the same text itself."""
    return "".join(f"{i:05d} The quick brown fox jumps over the lazy dog. éç abc\n"
                   for i in range(lines))


def notes_of(tree):
    """The form's one multi-line field, "Notes". By role: GTK 4 exports no name for it."""
    return tree.find("multiline_text_input")


def read_text(tree, node) -> str:
    """`node`'s text as an agent reads it, one page of the SDK after the other."""
    text, line = "", 1
    while line is not None:
        page = tree.text(node, start_line=line)
        text += page.text
        line = page.next_line
    return text


def row_of(tree, listed, text: str):
    """The row of `listed` that says `text`, of those in the tree. GTK 4 gives
    a row no name: the label in it has the words."""
    return next(row for row in tree.children(tree[listed.id])
                if text in (row.name, *(node.name for node in tree.children(row))))


def scroll_acts(core) -> int:
    """How many `scroll` acts the core let through."""
    return pointer_acts(core)["scroll", "allowed"]


# -- the page ------------------------------------------------------------------


def latency_cell(samples_ms: list[float]) -> str:
    if len(samples_ms) < TICKS:
        return f"> {LATENCY_LADDER_MS[-1]} ms"
    median = statistics.median(samples_ms)
    for rung in LATENCY_LADDER_MS:
        if median <= rung:
            return f"≤ {rung} ms"
    return f"> {LATENCY_LADDER_MS[-1]} ms"


def render(records: dict[str, dict]) -> str:
    """The page, from one record per column. Pure: the lint re-renders nothing."""
    notes: list[str] = []

    def cell(rec: dict, key: str) -> str:
        reason = rec.get("not_tested", {}).get(key)
        if reason is not None:
            if reason not in notes:
                notes.append(reason)
            return f"not tested [{notes.index(reason) + 1}]"
        return str(rec[key])

    head = "| Capability | " + " | ".join(
        f"{title}<br>{records[key]['version']}" for key, title in COLUMNS) + " |"
    rule = "|---|" + "---|" * len(COLUMNS)
    rows = ["| " + label + " | " + " | ".join(cell(records[k], key) for k, _ in COLUMNS) + " |"
            for label, key in ROWS]
    out = [HEADER, INTRO, head, rule, *rows, "", "## What each row measures", ""]
    out += [f"- **{label}**: {text}" for label, text in DEFINITIONS]
    out += ["", "## Not tested", ""]
    if notes:
        out += [f"{i}. {n}" for i, n in enumerate(notes, 1)]
    else:
        out.append("Every cell above was measured.")
    return "\n".join(out) + "\n"


def lint(text: str) -> list[str]:
    """Everything wrong with a page, as messages; [] for a page that passes."""
    problems = []
    if not text.startswith(HEADER):
        problems.append("the generated-file header is missing or was edited")
    table = [line for line in text.splitlines() if line.startswith("|")]
    if len(table) != 2 + len(ROWS):
        return problems + [f"the table has {len(table)} lines, not {2 + len(ROWS)}"]
    head = [c.strip() for c in table[0].strip("|").split("|")]
    for (_, title), got in zip(COLUMNS, head[1:]):
        if not got.startswith(title + "<br>") or got == title + "<br>":
            problems.append(f"column {got!r} is not {title!r} with its pinned version")
    if len(head) != 1 + len(COLUMNS):
        problems.append(f"{len(head) - 1} columns, not {len(COLUMNS)}")
    notes = re.findall(r"^(\d+)\. \S", text, re.M)
    for (label, _), line in zip(ROWS, table[2:]):
        cells = [c.strip() for c in line.strip("|").split("|")]
        if cells[0] != label:
            problems.append(f"row {cells[0]!r} where {label!r} belongs")
        for col, c in zip(COLUMNS, cells[1:]):
            if not any(f.match(c) for f in CELL_FORMS):
                problems.append(f"{label} / {col[1]}: {c!r} is prose, not a measured cell")
            m = re.match(r"^not tested \[(\d+)\]$", c)
            if m and m.group(1) not in notes:
                problems.append(f"{label} / {col[1]}: footnote {m.group(1)} has no reason")
    for label, _ in DEFINITIONS:
        if f"- **{label}**: " not in text:
            problems.append(f"no measurement definition for {label!r}")
    return problems


class PublishedPage(unittest.TestCase):
    """The lint: the published page's cells are measurements, not prose."""

    def test_the_published_page_has_only_measured_cells(self):
        self.assertTrue(PAGE.is_file(), f"{PAGE} is missing: the matrix is unpublished")
        self.assertEqual(lint(PAGE.read_text(encoding="utf-8")), [])

    def test_the_lint_rejects_prose_and_unexplained_gaps(self):
        # The lint is watched failing on every shape it exists to refuse.
        good = render({k: {"version": "1.0", "nodes": 3, "roles_mapped": "3/3",
                           "names_present": "2/3", "actionable": 1, "latency": "≤ 50 ms",
                           "long_text": "60/60", "revealed": "5/5, 0 by wheel", "listed": "9/9"}
                       for k, _ in COLUMNS})
        self.assertEqual(lint(good), [])
        self.assertTrue(lint(good.replace("| 2/3 |", "| mostly |", 1)))
        self.assertTrue(lint(good.replace("| 2/3 |", "| not tested |", 1)))
        self.assertTrue(lint(good.replace("| 2/3 |", "| not tested [7] |", 1)))
        self.assertTrue(lint(good.replace("| 5/5, 0 by wheel |", "| 5/5, slowly |", 1)))
        self.assertTrue(lint(good.replace("<br>1.0", "<br>", 1)))
        self.assertTrue(lint(good.replace("GENERATED FILE", "generated file")))
        self.assertTrue(lint(good.replace("| actionable nodes |", "| clickable |")))
        gap = render({k: {"version": "1.0", "nodes": 0, "roles_mapped": None,
                          "names_present": None, "actionable": 0, "latency": None,
                          "long_text": "0/60", "revealed": "0/5, 0 by wheel", "listed": "0/9",
                          "not_tested": {"roles_mapped": "no tree", "names_present": "no tree",
                                         "latency": "no tree"}}
                      for k, _ in COLUMNS})
        self.assertEqual(lint(gap), [])
        self.assertIn("1. no tree", gap)


# -- the five apps -------------------------------------------------------------
#
# Each returns (pinned version for the column header, Core keyword arguments).
# Every one is a hard failure when its fixture is missing or is not the pinned
# build: the generation never writes "not tested" for a fixture it could not run.

WLR_ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
}


class FixtureMissing(Exception):
    pass


def _exe(path: pathlib.Path, how: str) -> str:
    if not (path.is_file() and os.access(path, os.X_OK)):
        raise FixtureMissing(f"no {path}: {how}")
    return str(path)


def _out(argv: list[str]) -> str:
    import subprocess

    r = subprocess.run(argv, capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        raise FixtureMissing(f"{argv[0]} failed: {r.stderr.strip()[-300:]}")
    return r.stdout.strip()


def app_firefox(pin, work: pathlib.Path):
    import subprocess

    fetch = FF_DIR / "fetch-esr.sh"
    binary = subprocess.run(["bash", str(fetch), "--print"], capture_output=True,
                            text=True).stdout.strip()
    _exe(pathlib.Path(binary or "/nonexistent"), "run shim/tests/firefox/fetch-esr.sh")
    if subprocess.run(["bash", str(fetch), "--verify-only"], capture_output=True).returncode:
        raise FixtureMissing("the pinned Firefox fails fetch-esr.sh --verify-only")
    version = read_pin(FF_DIR / "firefox-esr.pin")["VITRIN_FIREFOX_VERSION"]
    profile = work / "data" / "vitrin" / "realms" / "realm-0"
    shutil.copy(FF_DIR / "profile.user.js", profile / "user.js")
    env = dict(WLR_ENV, MOZ_ENABLE_WAYLAND="1", GDK_BACKEND="wayland", MOZ_ACCELERATED="0",
               LIBGL_ALWAYS_SOFTWARE="1", MOZ_CRASHREPORTER_DISABLE="1")
    return version, dict(
        command=str(pathlib.Path(binary).resolve()),
        args=["--profile", IN_REALM_HOME, "--no-remote",
              FORM_PAGE.resolve().as_uri() + TICK_QUERY],
        env=env, binds=(str(FORM_PAGE.resolve().parent),))


def app_chromium(pin, work):
    version = pin["VITRIN_CHROME_VERSION"]
    chrome = _exe(REPO / pin["VITRIN_TOOLKITS_DIR"] / f"chrome-{version}" / "chrome-linux64"
                  / "chrome", "run shim/tests/toolkits/fetch.sh chromium")
    if f" {version}" not in _out([chrome, "--version"]):
        raise FixtureMissing(f"the unpacked Chrome is not {version}")
    # The flags are a11y_toolkits.py's, which says why each is there.
    return version, dict(
        command=chrome,
        args=["--ozone-platform=wayland", "--force-renderer-accessibility", "--no-sandbox",
              "--disable-gpu", "--disable-dev-shm-usage", "--no-first-run",
              "--no-default-browser-check", "--disable-extensions",
              "--disable-component-update", "--disable-background-networking",
              f"--user-data-dir={IN_REALM_HOME}/chrome-profile",
              FORM_PAGE.resolve().as_uri() + TICK_QUERY],
        env=dict(WLR_ENV, ACCESSIBILITY_ENABLED="1"),
        binds=(str(FORM_PAGE.resolve().parent),))


def app_gtk4(pin, work):
    got = _out([sys.executable, "-I", "-c",
                "import gi; gi.require_version('Gtk', '4.0'); from gi.repository import Gtk;"
                "print('%d.%d.%d' % (Gtk.get_major_version(), Gtk.get_minor_version(),"
                " Gtk.get_micro_version()))"])
    if got != pin["VITRIN_GTK4_VERSION"]:
        raise FixtureMissing(f"GTK 4 is {got}, the pin says {pin['VITRIN_GTK4_VERSION']}")
    return got, dict(
        command="/usr/bin/python3",
        args=[str(SHIM_TESTS / "a11y_gtk4_app.py")],
        env=dict(WLR_ENV, GDK_BACKEND="wayland", GSK_RENDERER="cairo",
                 VITRIN_A11Y_TICK_MS=str(TICK_MS)),
        binds=(str(SHIM_TESTS),))


def app_qt6(pin, work):
    venv = REPO / pin["VITRIN_TOOLKITS_DIR"] / "qt6-venv"
    py = _exe(venv / "bin" / "python", "run shim/tests/toolkits/fetch.sh qt6")
    want = f"{pin['VITRIN_QT6_VERSION']} {pin['VITRIN_PYQT6_VERSION']}"
    got = _out([py, "-I", "-c", "from PyQt6.QtCore import qVersion, PYQT_VERSION_STR;"
                "print(qVersion(), PYQT_VERSION_STR)"])
    if got != want:
        raise FixtureMissing(f"PyQt6 reports {got!r}, the pin says {want!r}")
    site = _out([py, "-I", "-c", "import PyQt6, os; print(os.path.dirname(os.path.dirname("
                 "PyQt6.__file__)))"])
    # The system interpreter with the venv's site-packages on its path: the
    # realm execs the command it is given, and a venv is found from the path
    # the interpreter was started by, which the realm does not keep.
    return pin["VITRIN_QT6_VERSION"], dict(
        command="/usr/bin/python3",
        args=[str(SHIM_TESTS / "toolkits" / "qt6_app.py")],
        env=dict(WLR_ENV, QT_QPA_PLATFORM="wayland", QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1",
                 PYTHONPATH=site, VITRIN_A11Y_TICK_MS=str(TICK_MS)),
        binds=(str(SHIM_TESTS), str(venv)))


def app_qt6_list(pin, work):
    """Qt Quick's virtualized list, from the wheels of the Qt 6 column."""
    version, spec = app_qt6(pin, work)
    return version, {**spec, "args": [str(SHIM_TESTS / "toolkits" / "qt6_list.py")]}


def app_gpui(pin, work):
    app = _exe(REPO / pin["VITRIN_TOOLKITS_DIR"] / "gpui-target" / "debug" / "vitrin-gpui-form",
               "run shim/tests/toolkits/fetch.sh gpui")
    want = ("gpui {0}, gpui_platform_linux {0}, accesskit {1}, accesskit_unix {2}".format(
        pin["VITRIN_GPUI_VERSION"], pin["VITRIN_GPUI_ACCESSKIT_VERSION"],
        pin["VITRIN_GPUI_ACCESSKIT_UNIX_VERSION"]))
    got = _out([app, "--version"])
    if got != want:
        raise FixtureMissing(f"the GPUI fixture was built from {got!r}, the pin says {want!r}")
    return (f"gpui {pin['VITRIN_GPUI_VERSION']}, accesskit {pin['VITRIN_GPUI_ACCESSKIT_VERSION']}",
            dict(command=app, args=[], env=dict(WLR_ENV, VITRIN_A11Y_TICK_MS=str(TICK_MS)),
                 binds=()))


APPS = {"firefox": app_firefox, "chromium": app_chromium, "gtk4": app_gtk4,
        "qt6": app_qt6, "qt6-list": app_qt6_list, "gpui": app_gpui}


# -- measuring one ---------------------------------------------------------------

TICK_NAME = re.compile(r"^tick (\d+)$")


def shape(tree) -> tuple:
    roles = sorted(n.role.name.lower() for n in tree)
    named = sum(1 for n in tree if n.name)
    return (len(tree), tuple(roles), named)


def observe(grant):
    """One observation, or None while the realm has no surface yet.

    A use refused `RateLimited` waits out the core's hint and counts as no
    observation, as an agent would: the latency poll asks faster than the
    observe verb's bucket refills, and that bound is part of what an agent
    gets.
    """
    try:
        return grant.observe_tree()
    except errors.NoSurface:
        return None
    except errors.RateLimited as e:
        time.sleep(max(e.retry_after_ms, 1) / 1000)
        return None


def measure(grant) -> dict:
    start, prev, looks, settled = time.monotonic(), None, 0, None
    while time.monotonic() - start < LIMIT_S:
        obs = observe(grant)
        cur = shape(obs.tree) if obs is not None else None
        if cur is None or cur[0] == 0:
            looks = 0
        else:
            looks = looks + 1 if cur == prev else 1
        if looks == SETTLED_LOOKS:
            settled = obs.tree
            break
        prev = cur
        time.sleep(SETTLE_S)
    if settled is None:
        gap = "the agent got no settled tree"
        return {"nodes": 0, "roles_mapped": None, "names_present": None, "actionable": 0,
                "latency": None, "not_tested": {k: gap for k in
                                                ("roles_mapped", "names_present", "latency")}}
    nodes = list(settled)
    total = len(nodes)
    rec = {
        "nodes": total,
        "roles_mapped": f"{sum(1 for n in nodes if n.role.name.lower() != 'unknown')}/{total}",
        "names_present": f"{sum(1 for n in nodes if n.name)}/{total}",
        "actionable": sum(1 for n in nodes if n.role.name.lower() in ACTIONABLE_ROLES),
    }
    seen: dict[int, float] = {}
    deadline = time.monotonic() + TICK_WINDOW_S
    while len(seen) < TICKS + 1 and time.monotonic() < deadline:
        obs = observe(grant)
        now_ms = time.time_ns() / 1e6
        if obs is not None:
            for n in obs.tree:
                m = TICK_NAME.match(n.name or "")
                if m and int(m.group(1)) not in seen:
                    seen[int(m.group(1))] = now_ms
        time.sleep(POLL_S)
    # The first value seen may predate the first poll; it says nothing about
    # latency, so it is dropped (and replaced by one more tick).
    samples = sorted((seen[t] - t for t in sorted(seen)[1:]))
    rec["latency_ms"] = [round(s, 1) for s in samples]
    rec["latency"] = latency_cell(samples)
    return rec


class Columns(IntegrationTest):
    """Boots a column's app in a realm. `test_real_long_text.py` and
    `test_real_no_scroll.py` do too."""

    def setUp(self) -> None:
        super().setUp()
        self.out = os.environ.get("VITRIN_SEMANTIC_COVERAGE")
        if not self.out:
            self.skipTest("VITRIN_SEMANTIC_COVERAGE is unset: the matrix is generated by CI's "
                          "semantic-coverage job, which needs the pinned toolkit fixtures")
        shim = os.environ.get("VITRIN_C_SHIM_BIN")
        if not shim or not os.access(shim, os.X_OK):
            self.fail(f"VITRIN_C_SHIM_BIN={shim!r} names no built C shim; the matrix "
                      "measures the real shim and refuses to run without it")
        self.shim_bin = pathlib.Path(shim)

    def boot(self, key: str, pin: dict, env: dict[str, str] | None = None,
             files: dict[str, str] | None = None, query: str = TICK_QUERY):
        """The core whose realm runs `key`'s app, with `env` added to the app's
        environment, `files` written to its home and `query` in a browser's
        URL; that home; the version."""
        # The suite's per-test deadline (IntegrationTest) covers one app, not
        # five in a row: each app gets its own, as long as its worst case.
        signal.alarm(int(LIMIT_S + TICK_WINDOW_S + 120))
        work = pathlib.Path(tempfile.mkdtemp(prefix=f"vitrin-cov-{key}-"))
        self.addCleanup(shutil.rmtree, work, ignore_errors=True)
        rt = work / "rt"
        profile = rt / "data" / "vitrin" / "realms" / "realm-0"
        profile.mkdir(parents=True)
        # 0700 down the chain: the core audits every component of the
        # realm's storage it did not create itself.
        for part in (rt, rt / "data", rt / "data" / "vitrin", profile.parent, profile):
            part.chmod(0o700)
        for name, text in (files or {}).items():
            (profile / name).write_text(text, encoding="utf-8", newline="")
        version, spec = APPS[key](pin, rt)
        env = {**spec["env"], **(env or {})}
        for attempt in range(1, BOOTS + 1):
            try:
                return self.core(
                    size=REALM_SIZE,
                    shim=str(self.shim_bin),
                    command=spec["command"],
                    args=[arg.replace(TICK_QUERY, query) for arg in spec["args"]],
                    env_allow=tuple(env),
                    extra_env=env,
                    binds=spec["binds"],
                    runtime_dir=str(rt),
                    log_file=str(work / "core.log"),
                ), profile, version
            except CoreFailed as e:
                if "helper_timeout" not in str(e) or attempt == BOOTS:
                    raise
                print(f"semantic-coverage: {key}: helper_timeout, boot {attempt} of {BOOTS}",
                      file=sys.stderr, flush=True)
                time.sleep(2.0 * attempt)
        raise AssertionError("unreachable: the last boot returns or raises")

    def boot_far(self, key: str, pin: dict):
        """`boot` with the long text and the two lists in the app: the core, an
        agent's grant on the whole realm, its first observation of a window at
        rest, and the version."""
        core, _, version = self.boot(
            key, pin,
            env={"VITRIN_A11Y_NOTES": f"{IN_REALM_HOME}/notes.txt",
                 "VITRIN_A11Y_ROWS": str(LIST_ROWS), "VITRIN_A11Y_TICK_MS": "0"},
            files={"notes.txt": document()}, query=FAR_QUERY)
        agent = whole_realm_grant(core.connect())
        obs = await_tree(
            self, agent,
            lambda t: notes_of(t) is not None and t.find("list", "Messages") is not None,
            f"{key}: the app with the long text and the lists", LIMIT_S, REST_S)
        return core, agent, obs, version


class Regenerate(Columns):
    """Boot the five apps in realms, measure, and write the page."""

    def measure_app(self, key: str, pin: dict) -> dict:
        core, _, version = self.boot(key, pin)
        conn = core.connect()
        try:
            grant = whole_realm_grant(conn, verbs=("observe",))
            rec = measure(grant)
        finally:
            conn.close()
            core.terminate()
        rec["version"] = version
        rec.update(self.measure_far(key, pin))
        print(f"semantic-coverage: {key} ({version}): {rec}", file=sys.stderr, flush=True)
        return rec

    def measure_far(self, key: str, pin: dict) -> dict:
        """The rows on what is not on screen, from a second boot."""
        core, agent, obs, _ = self.boot_far(key, pin)
        signal.alarm(int(len(FAR_ROWS) * REVEAL_S + READ_S + 120))
        held, served = document().encode(), read_text(obs.tree, notes_of(obs.tree)).encode()
        same = len(os.path.commonprefix((held, served)))
        rec = {"long_text": f"{same}/{len(held)}", "long_text_served": len(served)}

        shown = wheel = 0
        messages = obs.tree.find("list", "Messages")
        for n in FAR_ROWS:
            row = row_of(obs.tree, messages, f"Message {n}")
            before = scroll_acts(core)
            try:
                obs = agent.reveal(row, expected_epoch=obs.epoch, timeout=REVEAL_S)
            except RevealFailed as e:
                print(f"semantic-coverage: {key}: {e}", file=sys.stderr, flush=True)
                obs = await_tree(self, agent, lambda _: True, "no tree")
                continue
            shown += 1
            wheel += scroll_acts(core) > before
        rec["revealed"] = f"{shown}/{len(FAR_ROWS)}, {wheel} by wheel"

        name, word = "Contacts", "Contact"
        if key == "qt6":
            core.terminate()
            name, word = "Rows", "Row"
            core, _, _ = self.boot("qt6-list", pin)
            signal.alarm(int(LIMIT_S + READ_S + 120))
            agent = whole_realm_grant(core.connect())
            obs = await_tree(self, agent, lambda t: t.find("list", name) is not None,
                             "qt6: the list app", LIMIT_S, REST_S)
        read = agent.rows(obs.tree.find("list", name), count=LIST_ROWS, timeout=READ_S)
        right = sum(row.index is not None and row.text == f"{word} {row.index + 1}"
                    for row in read.rows)
        rec["listed"] = f"{right}/{LIST_ROWS}"
        rec["listed_as"] = f"{read.state}, stopped: {read.stopped}, scrolls: {scroll_acts(core)}"
        core.terminate()
        return rec

    def test_the_matrix_is_regenerated(self):
        pin = read_pin(TOOLKITS_PIN)
        only = [k for k in os.environ.get("VITRIN_SEMANTIC_COVERAGE_ONLY", "").split(",") if k]
        records = {}
        for key, _ in COLUMNS:
            if only and key not in only:
                continue
            try:
                records[key] = self.measure_app(key, pin)
            except FixtureMissing as e:
                self.fail(f"{key}: {e}. A fixture that cannot run fails the matrix; it is "
                          "never published as 'not tested'.")
        if only:
            self.skipTest(f"VITRIN_SEMANTIC_COVERAGE_ONLY={only}: measured, page not written")
        page = render(records)
        self.assertEqual(lint(page), [])
        tmp = pathlib.Path(self.out + ".part")
        tmp.write_text(page, encoding="utf-8")
        os.replace(tmp, self.out)


if __name__ == "__main__":
    unittest.main()
