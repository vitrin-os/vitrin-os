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
