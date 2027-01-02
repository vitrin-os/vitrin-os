# SPDX-License-Identifier: Apache-2.0
"""The in-realm half of the egress gates (P2.7.3, P2.7.4 and P2.7.6, issues #197,
#198 and #200).

This file is the realm's **app**. It is copied, never bound from the checkout,
into a directory the realm's `binds` list names, and it decides nothing: it
runs what the gate leaves in the realm's `HOME` and writes down what happened
and when. `test_real_ssh_localhost.py` starts a second one outside the realm and
leaves it the same orders, which is that gate's positive control. Every instant
is `time.monotonic()`, which is one clock for the whole machine: a realm has no
time namespace, so the two halves' numbers subtract.

An order is `order-N.json`, its report `report-N.json`, both put in place by
rename so neither side reads half a file. Orders run side by side, each on its
own thread. The kinds:

* `{"run": ARGV}`: one program, with this process's environment, which is the
  one the core composed. The report has its exit status and what it wrote. It is
  killed after `RUN_S`, or with `"within": S` after S seconds.
* `{"ask": [HOST, PORT], "count": N}`: one HTTP `CONNECT` after another through
  the address in this process's own `https_proxy`, each on a connection of its
  own. With `"at": T` they begin at the instant T; with `"flat_out": F` they are
  `GAP_S` apart until F; with `"after_refusal": M` only M more follow the first
  refusal.
* `{"resolve": NAME, "send": [ADDRESS, ...]}`: what this process finds when it
  goes looking for a resolver of its own. Each part's report is the name of the
  error it met, or null where it met none.
* `{"hold": [HOST, PORT]}`: one `CONNECT` that is admitted and then left open:
  when it was admitted, and when its end was read.
* `{"abstract": NAME}`: connect to the abstract socket of that name, send a byte
  and read one back.
* `{"loopback": true}`: the same over `127.0.0.1`, with a listener of this
  process's own.
"""

from __future__ import annotations

import base64
import errno
import json
import os
import pathlib
import socket
import subprocess
import sys
import threading
import time
import urllib.parse
from collections.abc import Callable


#: Slow enough that the proxy never spaces the connections out itself.
GAP_S = 0.025

#: How long a program may take where its order does not say.
RUN_S = 120


def run(order: dict) -> dict:
    started = time.monotonic()
    done = subprocess.run(
        order["run"], stdin=subprocess.DEVNULL, capture_output=True,
        timeout=order.get("within", RUN_S),
    )
    return {
        "started": started,
        "ended": time.monotonic(),
        "status": done.returncode,
        "stdout": base64.b64encode(done.stdout).decode(),
        "stderr": done.stderr.decode(errors="replace"),
    }


def own_proxy() -> tuple[str, int]:
    """The address in this process's own `https_proxy`."""
    parsed = urllib.parse.urlsplit(os.environ["https_proxy"])
    return parsed.hostname, parsed.port


def connect_once(proxy: tuple[str, int], host: str, port: int) -> dict:
    """One `CONNECT`: when it was asked, when it was answered, and the answer."""
    asked = time.monotonic()
    with socket.create_connection(proxy, timeout=30) as sock:
        answer = connect_over(sock, host, port)
        answered = time.monotonic()
    return {"asked": asked, "answered": answered, **answer}


def connect_over(sock: socket.socket, host: str, port: int) -> dict:
    """Ask for one tunnel over `sock`, and read the answer."""
    sock.sendall(f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
    head = b""
    while b"\r\n\r\n" not in head:
        chunk = sock.recv(4096)
        if not chunk:
            break
        head += chunk
    lines = head.split(b"\r\n\r\n", 1)[0].decode("latin-1").split("\r\n")
    fields = dict(line.split(": ", 1) for line in lines[1:] if ": " in line)
    words = lines[0].split(" ")
    return {
        "status": int(words[1]) if len(words) > 1 else 0,
        "refused": fields.get("X-Vitrin-Refused"),
        "retry_after_ms": int(fields.get("X-Vitrin-Retry-After-Ms", 0)),
    }


def ask(order: dict) -> dict:
    proxy = own_proxy()
    host, port = order["ask"]
    time.sleep(max(0.0, order.get("at", 0.0) - time.monotonic()))
    answers = []
    refused = 0
    for _ in range(order["count"]):
        answers.append(connect_once(proxy, host, port))
        refused += answers[-1]["refused"] is not None
        if refused > order.get("after_refusal", order["count"]):
            break
        # Never past the instant: the sleep would then be measured with it.
        time.sleep(min(GAP_S, max(0.0, order.get("flat_out", 0.0) - time.monotonic())))
    return {"answers": answers}


def met(attempt: Callable[[], object]) -> str | None:
    """The name of the error `attempt` meets, or `None`."""
    try:
        attempt()
    except socket.gaierror as exc:  # an `OSError` too, with numbers of its own
        names = (name for name in dir(socket) if name.startswith("EAI_"))
        return next((name for name in names if getattr(socket, name) == exc.errno), str(exc))
    except OSError as exc:
        return errno.errorcode[exc.errno]
    return None


def resolve(order: dict) -> dict:
    def send(address: str) -> None:
        family = socket.AF_INET6 if ":" in address else socket.AF_INET
        with socket.socket(family, socket.SOCK_DGRAM) as sock:
            sock.sendto(bytes(12), (address, 53))

    return {
        "resolv_conf": met(lambda: open("/etc/resolv.conf", "rb").close()),
        "copies": [name for name in os.listdir("/etc") if "resolv.conf" in name],
        "sent": {address: met(lambda: send(address)) for address in order["send"]},
        "getaddrinfo": met(lambda: socket.getaddrinfo(order["resolve"], 80)),
    }


def hold(order: dict) -> dict:
    host, port = order["hold"]
    with socket.create_connection(own_proxy(), timeout=60) as sock:
        answer = connect_over(sock, host, port)
        admitted = time.monotonic()
        try:
            left = len(sock.recv(1))
        except ConnectionResetError:
            left = 0
        return {**answer, "admitted": admitted, "bytes": left, "ended": time.monotonic()}


def byte_and_back(sock: socket.socket) -> None:
    sock.sendall(b"?")
    if sock.recv(1) != b"!":
        raise OSError(errno.EPROTO, "no byte came back")


def abstract(order: dict) -> dict:
    def attempt() -> None:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.settimeout(10)
            sock.connect("\0" + order["abstract"])
            byte_and_back(sock)

    return {"met": met(attempt)}


def loopback(_order: dict) -> dict:
    def serve(listener: socket.socket) -> None:
        peer, _ = listener.accept()
        with peer:
            peer.sendall(peer.recv(1).replace(b"?", b"!"))

    def attempt() -> None:
        with socket.socket() as listener, socket.socket() as sock:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            threading.Thread(target=serve, args=(listener,), daemon=True).start()
            sock.settimeout(10)
            sock.connect(listener.getsockname())
            byte_and_back(sock)

    return {"met": met(attempt)}


KINDS = {
    "run": run,
    "ask": ask,
    "resolve": resolve,
    "hold": hold,
    "abstract": abstract,
    "loopback": loopback,
}


def carry_out(path: pathlib.Path) -> None:
    order = json.loads(path.read_text())
    try:
        report = next(do for kind, do in KINDS.items() if kind in order)(order)
    except Exception as exc:  # the harness fails on it, with the reason
        report = {"error": f"{type(exc).__name__}: {exc}"}
    target = path.with_name(path.name.replace("order-", "report-"))
    scratch = target.with_suffix(".tmp")
    scratch.write_text(json.dumps(report))
    scratch.rename(target)


def main() -> None:
    home = pathlib.Path(os.environ["HOME"])
    (home / "environment.tmp").write_text(json.dumps(dict(os.environ)))
    (home / "environment.tmp").rename(home / "environment.json")
    taken: set[str] = set()
    while True:
        for path in home.glob("order-*.json"):
            if path.name not in taken:
                taken.add(path.name)
                threading.Thread(target=carry_out, args=(path,), daemon=True).start()
        time.sleep(0.01)


if __name__ == "__main__":
    sys.exit(main())
