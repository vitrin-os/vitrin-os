# SPDX-License-Identifier: MPL-2.0
"""The Qt 6 app of the accessibility coverage matrix (P2.1.11, issue #333).

The same form as shim/tests/a11y_gtk4_app.py and
shim/tests/firefox/pages/a11y-form.html, built from Qt Widgets, so the
matrix's columns name the same things through each toolkit. Nothing in it
changes over time, so a walk settles.

Qt speaks AT-SPI itself. It registers its tree only once accessibility is on:
it reads org.a11y.Status.IsEnabled from its session bus, where the shim
answers true, and QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 (set by
a11y_toolkits.py) turns it on without that lookup.

VITRIN_A11Y_TICK_MS=N makes the heading's text `tick <ms since the epoch>`
every N ms, as every column's app does under that variable: the coverage
matrix (tests/integration/test_semantic_coverage.py) reads the time back out
of the tree to measure how long a change takes to reach an agent. Unset,
nothing changes.

VITRIN_A11Y_NOTES=PATH puts the text of the file at PATH in "Notes", and
VITRIN_A11Y_ROWS=N puts a list of N rows, "Messages", beside the form: the
matrix's rows on long texts and on what is off screen (P2.3.10). Qt Widgets'
own list has every row in its accessible tree, so the virtualized list is
another app's, qt6_list.py. The list is over the middle of the window: nothing
in the tree says that it scrolls, and there the SDK turns the wheel.
Unset, neither is there.
"""
import os
import sys
import time

from PyQt6.QtCore import Qt, QTimer
from PyQt6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QCheckBox,
    QComboBox,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QPlainTextEdit,
    QPushButton,
    QRadioButton,
    QVBoxLayout,
    QWidget,
)


def main():
    app = QApplication(sys.argv)
    app.setApplicationName("Vitrin form")
    win = QWidget()
    win.setWindowTitle("Vitrin form")
    box = QVBoxLayout()
    rows = int(os.environ.get("VITRIN_A11Y_ROWS") or 0)
    if rows > 0:
        both = QHBoxLayout(win)
        both.addLayout(box, 1)
        messages = QListWidget()
        messages.setAccessibleName("Messages")
        messages.addItems(["Message %d" % (i + 1) for i in range(rows)])
        both.addWidget(messages, 2)
    else:
        win.setLayout(box)
    head = QLabel("Sign in")
    box.addWidget(head)
    tick_ms = int(os.environ.get("VITRIN_A11Y_TICK_MS") or 0)
    if tick_ms > 0:
        tick = QTimer(win)
        tick.timeout.connect(lambda: head.setText("tick %d" % (time.time_ns() // 1000000)))
        tick.start(tick_ms)
    help_link = QLabel('<a href="https://example.invalid/help">Help</a>')
    help_link.setTextInteractionFlags(Qt.TextInteractionFlag.TextBrowserInteraction)
    box.addWidget(help_link)

    form = QFormLayout()
    form.addRow("User", QLineEdit("ayse"))
    password = QLineEdit("secret")
    password.setEchoMode(QLineEdit.EchoMode.Password)
    form.addRow("Password", password)
    search = QLineEdit()
    search.setPlaceholderText("Find")
    form.addRow("Search", search)
    box.addLayout(form)

    remember = QCheckBox("Remember me")
    remember.setChecked(True)
    box.addWidget(remember)
    some = QCheckBox("Some")
    some.setTristate(True)
    some.setCheckState(Qt.CheckState.PartiallyChecked)
    box.addWidget(some)

    plan = QGroupBox("Plan")
    plan_box = QVBoxLayout(plan)
    group = QButtonGroup(plan)
    free = QRadioButton("Free")
    free.setChecked(True)
    paid = QRadioButton("Paid")
    for radio in (free, paid):
        group.addButton(radio)
        plan_box.addWidget(radio)
    box.addWidget(plan)

    lower = QFormLayout()
    country = QComboBox()
    country.addItems(["TR", "DE"])
    country.setCurrentIndex(1)
    lower.addRow("Country", country)
    notes = QPlainTextEdit("a\nb")
    if os.environ.get("VITRIN_A11Y_NOTES"):
        with open(os.environ["VITRIN_A11Y_NOTES"], encoding="utf-8", newline="") as f:
            notes.setPlainText(f.read())
    lower.addRow("Notes", notes)
    box.addLayout(lower)

    bold = QPushButton("Bold")
    bold.setCheckable(True)
    bold.setChecked(True)
    box.addWidget(bold)
    send = QPushButton("Send")
    send.setEnabled(False)
    box.addWidget(send)

    win.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
