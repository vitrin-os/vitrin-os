# SPDX-License-Identifier: MPL-2.0
"""A Qt Quick app with a virtualized list (P2.2.11, issue #415).

Five hundred rows in a QML ListView, which makes items for the rows near the
view. It is the toolkit where reading the whole list fails: when the list is
scrolled Qt puts the new rows in its accessible tree and says nothing about it
on the bus, so the shim, and the agent behind it, keep the rows of before
(measured with Qt 6.12.1: one children-changed signal in a whole run). A read
has to say that it is partial.

Qt Quick comes with the pinned PyQt6 wheels (toolkits.pin). The environment is
qt6_app.py's.
"""
import sys

from PyQt6.QtGui import QGuiApplication
from PyQt6.QtQml import QQmlApplicationEngine

QML = b"""
import QtQuick
import QtQuick.Window

Window {
    visible: true; width: 1024; height: 760; title: "Vitrin rows"
    ListView {
        anchors.fill: parent; anchors.topMargin: 24; clip: true; model: 500
        Accessible.role: Accessible.List; Accessible.name: "Rows"
        delegate: Text {
            required property int index
            width: ListView.view.width; height: 24; text: "Row " + (index + 1)
            Accessible.role: Accessible.ListItem; Accessible.name: text
        }
    }
}
"""

app = QGuiApplication(sys.argv)
engine = QQmlApplicationEngine()
engine.loadData(QML)
if not engine.rootObjects():
    sys.exit("qt6_list.py: the window was not made")
sys.exit(app.exec())
