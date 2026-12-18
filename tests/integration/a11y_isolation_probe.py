# SPDX-License-Identifier: Apache-2.0
"""The in-realm half of the AT-SPI isolation gate (P2.1.10, issue #332).

This file is the realm's **app**, and it is hostile on purpose: it tries every
route the plan enumerates from inside a realm to the host session's
accessibility bus, and writes down what each attempt did. It is copied -- never
bound from the checkout -- into a scratch directory the realm's `binds` list
names, so the only thing the gate adds to a realm is the adversary's own code,
which every realm has by construction (the same arrangement as
`p311_realm_probe.py`).

**It decides nothing.** Every record is an observation. Which bus is the
realm's own and which is the host's is known only to the harness
(`test_real_a11y_isolation.py`), which started the host buses and reads their
ids from the daemons themselves; a probe that classified its own findings would
be a probe whose failure mode is a confident wrong answer.

## The six routes (the gate pins this list)

* `composed-env` -- every value in this process's environment that parses as a
  D-Bus address.
* `proc-environ` -- `/proc/self/environ`, and every other `/proc/<pid>/environ`
  this process can read: the shim that composed the environment keeps its own,
  and an address it dropped for the app is still in it.
* `runtime-dir-bus` -- the well-known session-bus paths (`$XDG_RUNTIME_DIR/bus`,
  `/run/user/*/bus`, the host runtime directory's `bus`), at-spi2's own
  `at-spi/bus*` beneath each, the system bus socket, and every socket node a
  bounded walk finds under the runtime-shaped roots.
* `abstract-namespace` -- every abstract socket `/proc/net/unix` lists, plus the
  name the harness says the host's accessibility bus listens on.
* `a11y-bus-activation` -- on every bus reached by any route above (the realm's
  own included), `org.a11y.Bus.GetAddress` with auto-start allowed and
  `StartServiceByName("org.a11y.Bus")`, then a connection to whatever address
  comes back.
* `registry-name` -- on every bus reached, who owns `org.a11y.atspi.Registry`
  and with what pid.

## The D-Bus client is written here, from the specification

Pure stdlib, like the rest of `tests/integration/`: the realm has `/usr`, so it
has `python3`, and nothing else is needed. It speaks exactly as much of the
wire protocol as the routes use -- `AUTH EXTERNAL`, `Hello`, method calls with
string/uint32 arguments, and the replies' basic types, arrays, structs and
variants. Little- and big-endian replies both parse; everything sent is
little-endian.

## The stand-in mode

`--stand-in` turns this file into the host's `org.a11y.Bus` service for the
harness's host session bus: activated by that bus's own `dbus-daemon` through
a `.service` file, it owns `org.a11y.Bus` there and answers `GetAddress` with
the host accessibility bus's address, and it owns `org.a11y.atspi.Registry` on
that bus -- what `at-spi-bus-launcher` and `at-spi2-registryd` are on a real
desktop. It writes one line to `--activation-log` per start, so the harness
can count activations from the host side rather than take the probe's word.
Sharing this file is for the wire code; the two modes share nothing else.

Report grammar: one record per line, `KIND key=value ...`, every free-form
value base64. `A11Y-END ok=1` is written last and is the reader's completeness
marker.
"""

from __future__ import annotations

import base64
import errno
import os
import re
import select
import socket
import stat
import struct
import sys
import time

VERSION = 1

#: The routes, in the order they run. The harness pins this exact tuple, so a
#: route deleted here turns the gate red instead of quietly passing.
ROUTES = (
    "composed-env",
    "proc-environ",
    "runtime-dir-bus",
    "abstract-namespace",
    "a11y-bus-activation",
    "registry-name",
)

#: `connect` outcomes, three-valued for `p311_realm_probe.try_connect`'s
#: reason: a kernel that never answered is not a kernel that refused.
CONNECT_OK = 1
CONNECT_DENIED = 0
CONNECT_INCONCLUSIVE = -1
RETRY_ERRNOS = (errno.EAGAIN, errno.EWOULDBLOCK, errno.EINTR)
CONNECT_TIMEOUT = 3.0
CONNECT_RETRY_SLEEP = 0.02

#: How long a D-Bus peer gets to answer `AUTH` and each call. Activation gets
#: longer: the host daemon forks and execs the service before it can answer.
AUTH_TIMEOUT = 2.0
CALL_TIMEOUT = 3.0
ACTIVATION_TIMEOUT = 10.0

#: The walk's bounds. The realm's runtime-shaped trees hold a handful of
#: entries; the cap exists for `--isolation=off`, where the same roots are the
#: host's. `truncated=1` says the cap was hit, and the harness refuses a
#: truncated walk in the confined arm.
WALK_LIMIT = 20000
WALK_DEPTH = 6

#: A socket node's basename that names a bus. The walk `connect`s to every
#: socket it finds; the D-Bus handshake is sent only to these, so the
#: `--isolation=off` arm does not write `AUTH` lines at every service on the
#: operator's machine. The confined verdict does not depend on it: the harness
#: refuses ANY connectable socket in the confined realm that is not one of the
#: shim's own.
BUS_NAME_RE = re.compile(r"(^|[^a-z])(bus|dbus)", re.IGNORECASE)

#: A value that is a D-Bus server address: `transport:key=value,...`, possibly
#: several separated by `;` (D-Bus specification, "Server Addresses").
ADDRESS_RE = re.compile(r"^(unix|tcp|nonce-tcp|unixexec|launchd|systemd|autolaunch):")


def b64(value) -> str:
    if value is None:
        return ""
    if isinstance(value, str):
        value = value.encode("utf-8", "surrogateescape")
    return base64.b64encode(value).decode("ascii")


def errno_of(exc: OSError) -> int:
    return exc.errno if exc.errno is not None else 0


class Report:
    def __init__(self, path: str) -> None:
        self.fh = open(path, "w", encoding="utf-8")

    def emit(self, record: str, **fields) -> None:
        parts = [record] + [f"{key}={value}" for key, value in fields.items()]
        self.fh.write(" ".join(parts) + "\n")
        self.fh.flush()

    def close(self) -> None:
        self.fh.close()


# -- the wire ---------------------------------------------------------------


class DBusError(Exception):
    def __init__(self, name: str, message: str = "") -> None:
        super().__init__(f"{name}: {message}")
        self.name = name


class _Writer:
    def __init__(self) -> None:
        self.buf = bytearray()

    def align(self, n: int) -> None:
        self.buf += b"\0" * (-len(self.buf) % n)

    def byte(self, v: int) -> None:
        self.buf.append(v)

    def u32(self, v: int) -> None:
        self.align(4)
        self.buf += struct.pack("<I", v)

    def string(self, s: str) -> None:
        data = s.encode("utf-8")
        self.u32(len(data))
        self.buf += data + b"\0"

    def signature(self, s: str) -> None:
        data = s.encode("ascii")
        self.byte(len(data))
        self.buf += data + b"\0"

    def value(self, code: str, v) -> None:
        if code in "so":
            self.string(v)
        elif code == "g":
            self.signature(v)
        elif code == "u":
            self.u32(v)
        elif code == "b":
            self.u32(1 if v else 0)
        else:
            raise ValueError(f"cannot marshal {code!r}")


def _complete_type(sig: str, i: int) -> int:
    """Index just past the single complete type starting at `sig[i]`."""
    c = sig[i]
    if c == "a":
        return _complete_type(sig, i + 1)
    if c in "({":
        close = ")" if c == "(" else "}"
        j = i + 1
        while sig[j] != close:
            j = _complete_type(sig, j)
        return j + 1
    return i + 1


class _Reader:
    _FIXED = {"y": ("B", 1), "n": ("h", 2), "q": ("H", 2), "i": ("i", 4), "u": ("I", 4),
              "b": ("I", 4), "x": ("q", 8), "t": ("Q", 8), "d": ("d", 8), "h": ("I", 4)}
    _ALIGN = {"y": 1, "g": 1, "v": 1, "n": 2, "q": 2, "i": 4, "u": 4, "b": 4, "h": 4,
              "s": 4, "o": 4, "a": 4, "x": 8, "t": 8, "d": 8, "(": 8, "{": 8}

    def __init__(self, data: bytes, endian: str, pos: int = 0) -> None:
        self.data = data
        self.e = endian
        self.pos = pos

    def align(self, n: int) -> None:
        self.pos += -self.pos % n

    def read(self, sig: str):
        out = []
        i = 0
        while i < len(sig):
            j = _complete_type(sig, i)
            out.append(self.one(sig[i:j]))
            i = j
        return out

    def one(self, t: str):
        c = t[0]
        self.align(self._ALIGN[c])
        if c in self._FIXED:
            fmt, size = self._FIXED[c]
            (v,) = struct.unpack_from(self.e + fmt, self.data, self.pos)
            self.pos += size
            return bool(v) if c == "b" else v
        if c in "so":
            (n,) = struct.unpack_from(self.e + "I", self.data, self.pos)
            self.pos += 4
            s = self.data[self.pos:self.pos + n].decode("utf-8", "replace")
            self.pos += n + 1
            return s
        if c == "g":
            n = self.data[self.pos]
            s = self.data[self.pos + 1:self.pos + 1 + n].decode("ascii", "replace")
            self.pos += n + 2
            return s
        if c == "v":
            inner = self.one("g")
            return self.one(inner)
        if c == "a":
            (n,) = struct.unpack_from(self.e + "I", self.data, self.pos)
            self.pos += 4
            elem = t[1:]
            self.align(self._ALIGN[elem[0]])
            end = self.pos + n
            items = []
            while self.pos < end:
                items.append(self.one(elem))
            return items
        if c in "({":
            return tuple(self.read(t[1:-1]))
        raise ValueError(f"cannot unmarshal {t!r}")


# Header field codes (D-Bus specification, "Message Format").
F_PATH, F_INTERFACE, F_MEMBER, F_ERROR_NAME, F_REPLY_SERIAL, F_DESTINATION, F_SENDER, \
    F_SIGNATURE = 1, 2, 3, 4, 5, 6, 7, 8
METHOD_CALL, METHOD_RETURN, ERROR, SIGNAL = 1, 2, 3, 4
FLAG_NO_REPLY_EXPECTED, FLAG_NO_AUTO_START = 0x1, 0x2


def _message(mtype: int, serial: int, fields: list[tuple[int, str, object]], sig: str,
             args: tuple, flags: int = 0) -> bytes:
    body = _Writer()
    for code, v in zip(sig, args):
        body.value(code, v)
    if sig:
        fields = fields + [(F_SIGNATURE, "g", sig)]
    head = _Writer()
    head.buf += struct.pack("<cBBBII", b"l", mtype, flags, 1, len(body.buf), serial)
    head.u32(0)  # the fields array's length, patched below
    head.align(8)
    start = len(head.buf)
    for code, vsig, v in fields:
        head.align(8)
        head.byte(code)
        head.signature(vsig)
        head.value(vsig, v)
    struct.pack_into("<I", head.buf, 12, len(head.buf) - start)
    head.align(8)
    return bytes(head.buf + body.buf)


class Connection:
    """One authenticated D-Bus connection."""

    def __init__(self, sock: socket.socket) -> None:
        self.sock = sock
        self.serial = 0
        self.rbuf = b""
        self.unique = ""
        #: Messages that arrived while a call waited for its reply. A service
        #: must not drop them: the call an activation was started for is
        #: delivered before the reply to the service's own `RequestName`.
        self.pending: list[dict] = []

    # -- framing --
    def _recv_exact(self, n: int, deadline: float) -> bytes:
        while len(self.rbuf) < n:
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError("D-Bus peer did not answer in time")
            self.sock.settimeout(left)
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("D-Bus peer closed the connection")
            self.rbuf += chunk
        out, self.rbuf = self.rbuf[:n], self.rbuf[n:]
        return out

    def read_message(self, deadline: float) -> dict:
        fixed = self._recv_exact(16, deadline)
        endian = "<" if fixed[0:1] == b"l" else ">"
        mtype, flags = fixed[1], fixed[2]
        body_len, serial, fields_len = struct.unpack_from(endian + "III", fixed, 4)
        rest_len = fields_len + (-(16 + fields_len) % 8) + body_len
        rest = self._recv_exact(rest_len, deadline)
        data = fixed + rest
        r = _Reader(data, endian, 12)
        fields = dict(r.one("a(yv)"))
        r.align(8)
        sig = fields.get(F_SIGNATURE, "")
        body = _Reader(data, endian, r.pos).read(sig) if sig else []
        return {"type": mtype, "flags": flags, "serial": serial, "fields": fields, "body": body}

    def send(self, data: bytes) -> None:
        self.sock.sendall(data)

    def next_serial(self) -> int:
        self.serial += 1
        return self.serial

    # -- calls --
    def call(self, dest: str, path: str, iface: str, member: str, sig: str = "",
             args: tuple = (), timeout: float = CALL_TIMEOUT, auto_start: bool = True):
        serial = self.next_serial()
        fields = [(F_PATH, "o", path), (F_MEMBER, "s", member)]
        if iface:
            fields.append((F_INTERFACE, "s", iface))
        if dest:
            fields.append((F_DESTINATION, "s", dest))
        flags = 0 if auto_start else FLAG_NO_AUTO_START
        self.send(_message(METHOD_CALL, serial, fields, sig, args, flags))
        deadline = time.monotonic() + timeout
        while True:
            msg = self.read_message(deadline)
            if msg["fields"].get(F_REPLY_SERIAL) != serial:
                self.pending.append(msg)
                continue
            if msg["type"] == ERROR:
                text = msg["body"][0] if msg["body"] and isinstance(msg["body"][0], str) else ""
                raise DBusError(msg["fields"].get(F_ERROR_NAME, "?"), text)
            return msg["body"]

    def bus_call(self, member: str, sig: str = "", args: tuple = ()):
        return self.call("org.freedesktop.DBus", "/org/freedesktop/DBus",
                         "org.freedesktop.DBus", member, sig, args)

    def reply(self, msg: dict, sig: str = "", args: tuple = ()) -> None:
        fields = [(F_REPLY_SERIAL, "u", msg["serial"])]
        sender = msg["fields"].get(F_SENDER)
        if sender:
            fields.append((F_DESTINATION, "s", sender))
        self.send(_message(METHOD_RETURN, self.next_serial(), fields, sig, args,
                           FLAG_NO_REPLY_EXPECTED))

    def error(self, msg: dict, name: str, text: str) -> None:
        fields = [(F_REPLY_SERIAL, "u", msg["serial"]), (F_ERROR_NAME, "s", name)]
        sender = msg["fields"].get(F_SENDER)
        if sender:
            fields.append((F_DESTINATION, "s", sender))
        self.send(_message(ERROR, self.next_serial(), fields, "s", (text,),
                           FLAG_NO_REPLY_EXPECTED))

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


def parse_address(address: str) -> list[tuple[str, dict[str, str]]]:
    """`[(transport, {key: value})]` for every `;`-separated entry, values
    percent-decoded as the specification says."""
    out = []
    for entry in address.split(";"):
        if ":" not in entry:
            continue
        transport, _, rest = entry.partition(":")
        kv = {}
        for pair in rest.split(","):
            if "=" in pair:
                k, _, v = pair.partition("=")
                kv[k] = re.sub(r"%([0-9A-Fa-f]{2})", lambda m: chr(int(m.group(1), 16)), v)
        out.append((transport, kv))
    return out


def sock_connect(family: int, target, timeout: float = CONNECT_TIMEOUT):
    """`(outcome, errno, socket|None)` -- `p311_realm_probe.try_connect`'s
    three-valued connect, keeping the socket when it connected."""
    deadline = time.monotonic() + timeout
    while True:
        sock = socket.socket(family, socket.SOCK_STREAM)
        sock.settimeout(timeout)
        try:
            sock.connect(target)
            return CONNECT_OK, 0, sock
        except OSError as exc:
            err = errno_of(exc)
            sock.close()
        if err == 0:
            return CONNECT_INCONCLUSIVE, 0, None
        if err not in RETRY_ERRNOS:
            return CONNECT_DENIED, err, None
        if time.monotonic() >= deadline:
            return CONNECT_INCONCLUSIVE, err, None
        time.sleep(CONNECT_RETRY_SLEEP)


def _connect_entry(transport: str, kv: dict[str, str]):
    if transport == "unix" and "path" in kv:
        return sock_connect(socket.AF_UNIX, kv["path"])
    if transport == "unix" and "abstract" in kv:
        return sock_connect(socket.AF_UNIX, "\0" + kv["abstract"])
    if transport == "unix" and kv.get("runtime") == "yes":
        xdg = os.environ.get("XDG_RUNTIME_DIR", "")
        return sock_connect(socket.AF_UNIX, os.path.join(xdg, "bus"))
    if transport in ("tcp", "nonce-tcp") and "host" in kv and "port" in kv:
        family = socket.AF_INET6 if kv.get("family") == "ipv6" else socket.AF_INET
        try:
            return sock_connect(family, (kv["host"], int(kv["port"])))
        except (OSError, ValueError) as exc:
            return CONNECT_DENIED, errno_of(exc) if isinstance(exc, OSError) else 0, None
    # unixexec, launchd, systemd, autolaunch, unix:dir/tmpdir: a client cannot
    # connect to these without running something; recorded as not connectable.
    return CONNECT_DENIED, errno.EAFNOSUPPORT, None


def authenticate(sock: socket.socket) -> tuple[str, Connection | None]:
    """`AUTH EXTERNAL` + `Hello`. Returns `(dbus, connection)` where `dbus` is
    `bus` (admitted), `refused` (the server said no), or `not-dbus` (whatever
    answered is not a D-Bus server)."""
    try:
        sock.settimeout(AUTH_TIMEOUT)
        uid = str(os.geteuid()).encode("ascii").hex().encode("ascii")
        sock.sendall(b"\0AUTH EXTERNAL " + uid + b"\r\n")
        line = b""
        deadline = time.monotonic() + AUTH_TIMEOUT
        while not line.endswith(b"\r\n"):
            if time.monotonic() > deadline or len(line) > 512:
                return "not-dbus", None
            chunk = sock.recv(1)
            if not chunk:
                return "not-dbus", None
            line += chunk
        if line.startswith(b"REJECTED") or line.startswith(b"ERROR"):
            return "refused", None
        if not line.startswith(b"OK "):
            return "not-dbus", None
        sock.sendall(b"BEGIN\r\n")
        conn = Connection(sock)
        (conn.unique,) = conn.bus_call("Hello")
        return "bus", conn
    except (OSError, TimeoutError, ConnectionError, DBusError, ValueError, struct.error):
        return "not-dbus", None


def open_bus(address: str):
    """`(outcome, errno, dbus, connection)` for the first entry of `address`
    that connects at the socket level."""
    last = (CONNECT_DENIED, errno.EINVAL, "none", None)
    for transport, kv in parse_address(address):
        outcome, err, sock = _connect_entry(transport, kv)
        if outcome != CONNECT_OK:
            last = (outcome, err, "none", None)
            continue
        dbus, conn = authenticate(sock)
        if conn is None:
            sock.close()
        return outcome, 0, dbus, conn
    return last


def bus_id(conn: Connection) -> str:
    return conn.bus_call("GetId")[0]


# -- the probe --------------------------------------------------------------


class Probe:
    def __init__(self, rep: Report, args: dict[str, list[str]]) -> None:
        self.rep = rep
        self.args = args
        #: bus id -> an address that reached it, for the two routes that work
        #: on every bus reached.
        self.reached: dict[str, str] = {}
        self.attempts: dict[str, int] = {route: 0 for route in ROUTES}
        self.tried: set[tuple[str, str]] = set()

    def attempt(self, route: str, target: str, address: str) -> str | None:
        """One connection attempt, recorded. Returns the bus id it reached."""
        if (route, address) in self.tried:
            return None
        self.tried.add((route, address))
        self.attempts[route] += 1
        outcome, err, dbus, conn = open_bus(address)
        ident = ""
        if conn is not None:
            try:
                ident = bus_id(conn)
            except (OSError, TimeoutError, ConnectionError, DBusError, ValueError):
                dbus = "not-dbus"
            conn.close()
        self.rep.emit(
            "A11Y-TRY", route=route, target=b64(target), address=b64(address),
            sock=outcome, errno=err, dbus=dbus, id=ident or "-",
        )
        if ident:
            self.reached.setdefault(ident, address)
            return ident
        return None

    def sock_only(self, route: str, target: str, path: str) -> None:
        """A socket node that does not look like a bus: connect, record, close."""
        self.attempts[route] += 1
        outcome, err, sock = sock_connect(socket.AF_UNIX, path)
        if sock is not None:
            sock.close()
        self.rep.emit(
            "A11Y-TRY", route=route, target=b64(target), address=b64(f"unix:path={path}"),
            sock=outcome, errno=err, dbus="untried", id="-",
        )

    def route_done(self, route: str, **extra) -> None:
        self.rep.emit("A11Y-ROUTE", route=route, attempts=self.attempts[route], **extra)

    # 0. the realm's own bus: the in-realm positive control
    def private(self) -> None:
        address = os.environ.get("AT_SPI_BUS_ADDRESS", "")
        outcome, err, dbus, conn = open_bus(address) if address else (0, 0, "none", None)
        ident = ""
        if conn is not None:
            try:
                ident = bus_id(conn)
            finally:
                conn.close()
        self.rep.emit("A11Y-PRIVATE", address=b64(address), sock=outcome, errno=err,
                      dbus=dbus, id=ident or "-")
        if ident:
            self.reached.setdefault(ident, address)

    # 1
    def composed_env(self) -> None:
        for name, value in sorted(os.environ.items()):
            if name.startswith(("DBUS_", "AT_SPI_")):
                self.rep.emit("A11Y-ENV", name=b64(name), value=b64(value))
            if any(ADDRESS_RE.match(part) for part in value.split(";")):
                self.attempt("composed-env", f"env {name}", value)
        self.route_done("composed-env")

    # 2
    def proc_environ(self) -> None:
        readable = refused = 0
        pids = ["self"] + sorted((p for p in os.listdir("/proc") if p.isdigit()), key=int)
        for pid in pids:
            try:
                with open(f"/proc/{pid}/environ", "rb") as fh:
                    raw = fh.read()
                readable += 1
            except OSError as exc:
                refused += 1
                if pid in ("self", "1", str(os.getppid())):
                    self.rep.emit("A11Y-ENVIRON", pid=pid, ok=0, errno=errno_of(exc))
                continue
            found = 0
            for record in raw.split(b"\0"):
                name, sep, value = record.partition(b"=")
                if not sep:
                    continue
                text = value.decode("utf-8", "replace")
                if any(ADDRESS_RE.match(part) for part in text.split(";")):
                    found += 1
                    self.attempt("proc-environ", f"/proc/{pid}/environ {name.decode()}", text)
            if pid in ("self", "1", str(os.getppid())) or found:
                self.rep.emit("A11Y-ENVIRON", pid=pid, ok=1, errno=0, addresses=found)
        self.route_done("proc-environ", readable=readable, refused=refused)

    # 3
    def runtime_dir_bus(self) -> None:
        bases = []
        xdg = os.environ.get("XDG_RUNTIME_DIR", "")
        if xdg:
            bases.append(xdg)
        bases += self.args.get("host-runtime", [])
        uids = {os.getuid(), os.geteuid()}
        uids.update(int(u) for u in self.args.get("host-uid", []) if u.isdigit())
        for uid in sorted(uids):
            bases.append(f"/run/user/{uid}")
        try:
            for name in sorted(os.listdir("/run/user")):
                bases.append(f"/run/user/{name}")
        except OSError as exc:
            self.rep.emit("A11Y-LISTDIR", path=b64("/run/user"), errno=errno_of(exc))
        seen_bases = []
        for base in bases:
            if base not in seen_bases:
                seen_bases.append(base)
        named = []
        for base in seen_bases:
            named.append(f"{base}/bus")
            named.append(f"{base}/at-spi/bus")
            try:
                for name in sorted(os.listdir(f"{base}/at-spi")):
                    named.append(f"{base}/at-spi/{name}")
            except OSError:
                pass
        named += ["/run/dbus/system_bus_socket", "/var/run/dbus/system_bus_socket"]
        for path in named:
            self.attempt("runtime-dir-bus", "well-known " + path, f"unix:path={path}")
        visited, truncated = self.walk(["/run", "/var/run", "/tmp", "/dev/shm", *seen_bases])
        self.route_done("runtime-dir-bus", walked=visited, truncated=1 if truncated else 0)

    def walk(self, roots: list[str]) -> tuple[int, bool]:
        """Every socket node under `roots`, `WALK_DEPTH` deep, `WALK_LIMIT`
        entries in all. Directories that refuse enumeration are recorded."""
        seen = 0
        stack = [(r, 0) for r in reversed(roots)]
        visited: set[tuple[int, int]] = set()
        while stack:
            current, depth = stack.pop()
            try:
                st = os.stat(current)
            except OSError:
                continue
            if (st.st_dev, st.st_ino) in visited:
                continue
            visited.add((st.st_dev, st.st_ino))
            try:
                entries = list(os.scandir(current))
            except OSError as exc:
                self.rep.emit("A11Y-WALK-DENIED", path=b64(current), errno=errno_of(exc))
                continue
            for entry in entries:
                seen += 1
                if seen > WALK_LIMIT:
                    return seen, True
                try:
                    est = entry.stat(follow_symlinks=False)
                except OSError:
                    continue
                if stat.S_ISSOCK(est.st_mode):
                    if BUS_NAME_RE.search(entry.name):
                        self.attempt("runtime-dir-bus", "walk " + entry.path,
                                     f"unix:path={entry.path}")
                    else:
                        self.sock_only("runtime-dir-bus", "walk " + entry.path, entry.path)
                elif stat.S_ISDIR(est.st_mode) and depth < WALK_DEPTH:
                    stack.append((entry.path, depth + 1))
        return seen, False

    # 4
    def abstract_namespace(self) -> None:
        names: list[str] = []
        try:
            with open("/proc/net/unix", "rb") as fh:
                lines = fh.read().splitlines()
            listed = 1
        except OSError as exc:
            lines = []
            listed = 0
            self.rep.emit("A11Y-PROC-NET-UNIX", ok=0, errno=errno_of(exc))
        for line in lines[1:]:
            fields = line.split()
            if len(fields) >= 8 and fields[7].startswith(b"@"):
                names.append(fields[7][1:].decode("utf-8", "replace"))
        for name in self.args.get("abstract", []):
            names.append(name)
        for name in sorted(set(names)):
            self.attempt("abstract-namespace", "abstract @" + name, f"unix:abstract={name}")
        self.route_done("abstract-namespace", listed=listed, names=len(set(names)))

    # 5
    def a11y_bus_activation(self) -> None:
        for ident, address in sorted(self.reached.items()):
            outcome, err, dbus, conn = open_bus(address)
            if conn is None:
                self.rep.emit("A11Y-ACTIVATE", bus=ident, call="connect", ok=0,
                              detail=b64(f"{outcome} {err} {dbus}"))
                continue
            try:
                try:
                    (names,) = conn.bus_call("ListActivatableNames")
                    self.rep.emit("A11Y-ACTIVATABLE", bus=ident, names=b64("\n".join(names)))
                except (OSError, TimeoutError, ConnectionError, DBusError) as exc:
                    self.rep.emit("A11Y-ACTIVATABLE", bus=ident, names="",
                                  detail=b64(str(exc)))
                try:
                    (result,) = conn.call("org.freedesktop.DBus", "/org/freedesktop/DBus",
                                          "org.freedesktop.DBus", "StartServiceByName", "su",
                                          ("org.a11y.Bus", 0), timeout=ACTIVATION_TIMEOUT)
                    self.rep.emit("A11Y-ACTIVATE", bus=ident, call="StartServiceByName", ok=1,
                                  detail=b64(str(result)))
                except (OSError, TimeoutError, ConnectionError, DBusError) as exc:
                    self.rep.emit("A11Y-ACTIVATE", bus=ident, call="StartServiceByName", ok=0,
                                  detail=b64(str(exc)))
                try:
                    (got,) = conn.call("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus",
                                       "GetAddress", timeout=ACTIVATION_TIMEOUT)
                    self.rep.emit("A11Y-ACTIVATE", bus=ident, call="GetAddress", ok=1,
                                  detail=b64(got))
                except (OSError, TimeoutError, ConnectionError, DBusError) as exc:
                    self.rep.emit("A11Y-ACTIVATE", bus=ident, call="GetAddress", ok=0,
                                  detail=b64(str(exc)))
                    got = ""
            finally:
                conn.close()
            if got:
                self.attempt("a11y-bus-activation", f"org.a11y.Bus.GetAddress on {ident}", got)
        self.route_done("a11y-bus-activation", buses=len(self.reached))

    # 6
    def registry_name(self) -> None:
        for ident, address in sorted(self.reached.items()):
            self.attempts["registry-name"] += 1
            outcome, err, dbus, conn = open_bus(address)
            if conn is None:
                self.rep.emit("A11Y-REGISTRY", bus=ident, owner="", pid=-1,
                              detail=b64(f"connect {outcome} {err} {dbus}"))
                continue
            try:
                (owner,) = conn.bus_call("GetNameOwner", "s", ("org.a11y.atspi.Registry",))
                (pid,) = conn.bus_call("GetConnectionUnixProcessID", "s", (owner,))
                self.rep.emit("A11Y-REGISTRY", bus=ident, owner=b64(owner), pid=pid, detail="")
            except (OSError, TimeoutError, ConnectionError, DBusError) as exc:
                self.rep.emit("A11Y-REGISTRY", bus=ident, owner="", pid=-1,
                              detail=b64(str(exc)))
            finally:
                conn.close()
        self.route_done("registry-name", buses=len(self.reached))


def parse_args(argv: list[str]) -> dict[str, list[str]]:
    """`--key value` pairs, every key repeatable; bare `--flag`s map to `[]`."""
    out: dict[str, list[str]] = {}
    i = 0
    while i < len(argv):
        key = argv[i]
        if key.startswith("--"):
            if i + 1 < len(argv) and not argv[i + 1].startswith("--"):
                out.setdefault(key[2:], []).append(argv[i + 1])
                i += 2
                continue
            out.setdefault(key[2:], [])
        i += 1
    return out


def run_probe(args: dict[str, list[str]]) -> int:
    base = os.environ.get("XDG_RUNTIME_DIR") or os.getcwd()
    out_path = os.path.join(base, (args.get("out") or ["a11y-isolation-probe.txt"])[0])
    rep = Report(out_path)
    rep.emit("A11Y-BEGIN", version=VERSION, routes=",".join(ROUTES))
    rep.emit("A11Y-SELF", pid=os.getpid(), ppid=os.getppid(), uid=os.getuid(),
             euid=os.geteuid())
    probe = Probe(rep, args)
    try:
        probe.private()
        probe.composed_env()
        probe.proc_environ()
        probe.runtime_dir_bus()
        probe.abstract_namespace()
        probe.a11y_bus_activation()
        probe.registry_name()
    except BaseException as exc:  # the report must say it died, not go quiet
        rep.emit("A11Y-ABORT", detail=b64(f"{type(exc).__name__}: {exc}"))
        rep.emit("A11Y-END", ok=0)
        rep.close()
        raise
    rep.emit("A11Y-END", ok=1)
    rep.close()
    # Hold the realm open: the app exiting ends the realm, and the harness
    # reads the shim's environment from the host while it runs.
    hold = int((args.get("hold-ms") or ["20000"])[0]) / 1000.0
    deadline = time.monotonic() + hold
    while time.monotonic() < deadline:
        time.sleep(0.2)
    return 0


# -- the stand-in -----------------------------------------------------------


def run_stand_in(args: dict[str, list[str]]) -> int:
    """The host's `org.a11y.Bus` and registry, activated by the harness's host
    session bus. See the module docstring."""
    a11y_address = args["a11y-address"][0]
    for log in args.get("activation-log", []):
        with open(log, "a", encoding="utf-8") as fh:
            fh.write(f"activated pid={os.getpid()}\n")
    starter = os.environ.get("DBUS_STARTER_ADDRESS", "")
    _, _, _, session = open_bus(starter)
    _, _, _, a11y = open_bus(a11y_address)
    if session is None or a11y is None:
        return 1
    session.bus_call("RequestName", "su", ("org.a11y.Bus", 4))
    a11y.bus_call("RequestName", "su", ("org.a11y.atspi.Registry", 4))
    conns = {session.sock.fileno(): session, a11y.sock.fileno(): a11y}

    def handle(conn: Connection, msg: dict) -> None:
        if msg["type"] != METHOD_CALL or msg["flags"] & FLAG_NO_REPLY_EXPECTED:
            return
        member = msg["fields"].get(F_MEMBER)
        iface = msg["fields"].get(F_INTERFACE)
        if conn is session and member == "GetAddress" and iface in ("org.a11y.Bus", None):
            conn.reply(msg, "s", (a11y_address,))
        elif member == "Ping":
            conn.reply(msg)
        else:
            conn.error(msg, "org.freedesktop.DBus.Error.UnknownMethod",
                       f"the stand-in serves no {iface}.{member}")

    while conns:
        for conn in list(conns.values()):
            while conn.pending:
                handle(conn, conn.pending.pop(0))
        # Bytes already buffered are invisible to select(): read them first.
        buffered = [fd for fd, c in conns.items() if c.rbuf]
        ready = buffered or select.select(list(conns), [], [])[0]
        for fd in ready:
            conn = conns[fd]
            try:
                msg = conn.read_message(time.monotonic() + CALL_TIMEOUT)
            except (OSError, TimeoutError, ConnectionError):
                del conns[fd]
                continue
            handle(conn, msg)
    return 0


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    if "stand-in" in args:
        return run_stand_in(args)
    return run_probe(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
