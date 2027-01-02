# SPDX-License-Identifier: MPL-2.0
"""A fresh, full, independent walk of an AT-SPI2 bus (P2.1.4, issue #326).

The convergence test compares the shim's mirror against THIS, never against
a value it computed itself. It shares no code with the collector
(shim/src/a11y.c): another language, another D-Bus library (GDBus, not
sd-bus), synchronous calls, and its own roots -- every connection on the bus
that answers at the AT-SPI root path, found by ListNames, not the registry's
embed list the collector keeps.

It prints the format documented at write_dump in shim/src/a11y.c, as bytes.
"""

from gi.repository import Gio, GLib

ROOT_PATH = "/org/a11y/atspi/accessible/root"
NULL_PATH = "/org/a11y/atspi/null"
ACCESSIBLE = "org.a11y.atspi.Accessible"
TEXT = "org.a11y.atspi.Text"
COMPONENT = "org.a11y.atspi.Component"
TABLE = "org.a11y.atspi.Table"
#: The roles of a list and of a row of one (AtspiRole): the only nodes that
#: are asked how many rows there are.
LISTS = {31, 55, 65, 66, 98}  # list, table, tree, tree_table, list_box
ROWS = {32, 90, 91}  # list_item, table_row, tree_item
ALERT = 2
#: AtspiCoordType WINDOW: the collector reads the same (shim/src/a11y.c).
COORD_TYPE_WINDOW = 1
MAX_DEPTH = 256


def connect(address):
    flags = (Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
             | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION)
    return Gio.DBusConnection.new_for_address_sync(address, flags, None, None)


def _call(conn, bus, path, iface, method, params, reply):
    """The unpacked reply tuple, or None when the app answered an error."""
    try:
        v = conn.call_sync(bus, path, iface, method, params,
                           GLib.VariantType.new(reply),
                           Gio.DBusCallFlags.NONE, 5000, None)
    except GLib.Error:
        return None
    return v.unpack()


def quote(s):
    out = bytearray(b'"')
    for byte in s.encode("utf-8", "surrogatepass"):
        if byte in (0x22, 0x5C):
            out += b"\\" + bytes([byte])
        elif byte < 0x20:
            out += b"\\u%04x" % byte
        else:
            out.append(byte)
    out += b'"'
    return bytes(out)


def _count(v):
    """An attribute that is a count, or 0."""
    return int(v) if v.isascii() and v.isdigit() and int(v) < 2**31 else 0


def _says_alert(roles):
    """Whether a page's `role` names an alert before an alertdialog."""
    named = [r for r in roles.lower().split() if r in ("alert", "alertdialog")]
    return named[:1] == ["alert"]


def _rows(conn, bus, path, role, ifaces):
    """What a list or a row says of how many rows there are."""
    attrs = _call(conn, bus, path, ACCESSIBLE, "GetAttributes", None, "(a{ss})")
    said = attrs[0] if attrs else {}
    n_rows = None
    if role in LISTS and TABLE in ifaces:
        n_rows = _call(conn, bus, path, "org.freedesktop.DBus.Properties", "Get",
                       GLib.Variant("(ss)", (TABLE, "NRows")), "(v)")
    counts = [_count(said.get(k, "")) for k in ("posinset", "setsize", "child-item-count")]
    counts.append(max(n_rows[0], 0) if n_rows else 0)
    counts.append(int(attrs is None or "tag" in said))
    return b" rows=%d,%d,%d,%d,%d" % tuple(counts)


def _node(conn, bus, path, depth, out):
    line = b"  " * depth + ("%s %s" % (bus, path)).encode()
    if depth > MAX_DEPTH:
        out.append(line + b" ?")
        return
    role = _call(conn, bus, path, ACCESSIBLE, "GetRole", None, "(u)")
    states = _call(conn, bus, path, ACCESSIBLE, "GetState", None, "(au)")
    name = _call(conn, bus, path, "org.freedesktop.DBus.Properties", "Get",
                 GLib.Variant("(ss)", (ACCESSIBLE, "Name")), "(v)")
    desc = _call(conn, bus, path, "org.freedesktop.DBus.Properties", "Get",
                 GLib.Variant("(ss)", (ACCESSIBLE, "Description")), "(v)")
    ifaces = _call(conn, bus, path, ACCESSIBLE, "GetInterfaces", None, "(as)")
    kids = _call(conn, bus, path, ACCESSIBLE, "GetChildren", None, "(a(so))")

    st = list(states[0]) if states else []
    st = (st + [0, 0])[:2]
    line += b" role=%d" % (role[0] if role else 0)
    line += b" states=%08x.%08x" % (st[0], st[1])
    line += b" name=" + quote(name[0] if name else "")
    line += b" desc=" + quote(desc[0] if desc else "")
    if ifaces and TEXT in ifaces[0]:
        text = _call(conn, bus, path, TEXT, "GetText",
                     GLib.Variant("(ii)", (0, -1)), "(s)")
        line += b" text=" + quote(text[0] if text else "")
    else:
        line += b" text=-"
    ext = None
    if ifaces and COMPONENT in ifaces[0]:
        ext = _call(conn, bus, path, COMPONENT, "GetExtents",
                    GLib.Variant("(u)", (COORD_TYPE_WINDOW,)), "((iiii))")
    if ext:
        line += b" ext=%d,%d,%d,%d" % tuple(ext[0])
    else:
        line += b" ext=-"
    if role and role[0] in LISTS | ROWS:
        line += _rows(conn, bus, path, role[0], ifaces[0] if ifaces else [])
    if role and role[0] == ALERT:
        attrs = _call(conn, bus, path, ACCESSIBLE, "GetAttributes", None, "(a{ss})")
        line += b" alert=%d" % _says_alert((attrs[0] if attrs else {}).get("xml-roles", ""))
    out.append(line)
    for kbus, kpath in (kids[0] if kids else []):
        if kpath != NULL_PATH:
            _node(conn, kbus, kpath, depth + 1, out)


def roots(conn):
    names = _call(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus",
                  "org.freedesktop.DBus", "ListNames", None, "(as)")[0]
    registry = _call(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus",
                     "org.freedesktop.DBus", "GetNameOwner",
                     GLib.Variant("(s)", ("org.a11y.atspi.Registry",)), "(s)")
    skip = {conn.get_unique_name(), registry[0] if registry else None}
    found = []
    for name in sorted(n for n in names if n.startswith(":") and n not in skip):
        if _call(conn, name, ROOT_PATH, ACCESSIBLE, "GetRole", None, "(u)") is not None:
            found.append(name)
    return found


def walk(conn):
    """The whole tree, one bytes line per node, roots in bus-name order."""
    out = []
    for bus in roots(conn):
        _node(conn, bus, ROOT_PATH, 0, out)
    return out
