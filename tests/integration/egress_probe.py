# SPDX-License-Identifier: Apache-2.0
"""The in-realm half of the egress gates (P2.7.3 and P2.7.4, issues #197, #198).

This file is the realm's **app**. It is copied, never bound from the checkout,
into a directory the realm's `binds` list names, and it decides nothing: it
runs what `test_real_egress.py` or `test_real_egress_pin.py` leaves in the
realm's `HOME` and writes down what happened and when. Every instant is
`time.monotonic()`, which is one clock for the whole machine: a realm has no
time namespace, so the two halves' numbers subtract.

An order is `order-N.json`, its report `report-N.json`, both put in place by
rename so neither side reads half a file. Orders run side by side, each on its
own thread. There are three kinds:

* `{"run": ARGV}`: one program, with this process's environment, which is the
  one the core composed. The report has its exit status and what it wrote.
* `{"ask": [HOST, PORT], "count": N}`: one HTTP `CONNECT` after another through
  the address in this process's own `https_proxy`, each on a connection of its
  own. With `"at": T` they begin at the instant T; with `"flat_out": F` they are
  `GAP_S` apart until F; with `"after_refusal": M` only M more follow the first
  refusal.
* `{"resolve": NAME, "send": [ADDRESS, ...]}`: what this process finds when it
  goes looking for a resolver of its own. Each part's report is the name of the
  error it met, or null where it met none.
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


def run(order: dict) -> dict:
    started = time.monotonic()
    done = subprocess.run(
        order["run"], stdin=subprocess.DEVNULL, capture_output=True, timeout=120
    )
    return {
        "started": started,
        "ended": time.monotonic(),
        "status": done.returncode,
        "stdout": base64.b64encode(done.stdout).decode(),
        "stderr": done.stderr.decode(errors="replace"),
    }


def connect_once(proxy: tuple[str, int], host: str, port: int) -> dict:
    """One `CONNECT`: when it was asked, when it was answered, and the answer."""
    asked = time.monotonic()
    with socket.create_connection(proxy, timeout=30) as sock:
        sock.sendall(f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = sock.recv(4096)
            if not chunk:
                break
            head += chunk
        answered = time.monotonic()
    lines = head.split(b"\r\n\r\n", 1)[0].decode("latin-1").split("\r\n")
    fields = dict(line.split(": ", 1) for line in lines[1:] if ": " in line)
    words = lines[0].split(" ")
    return {
        "asked": asked,
        "answered": answered,
        "status": int(words[1]) if len(words) > 1 else 0,
        "refused": fields.get("X-Vitrin-Refused"),
        "retry_after_ms": int(fields.get("X-Vitrin-Retry-After-Ms", 0)),
    }


def ask(order: dict) -> dict:
    parsed = urllib.parse.urlsplit(os.environ["https_proxy"])
    proxy = (parsed.hostname, parsed.port)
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
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.sendto(bytes(12), (address, 53))

    return {
        "resolv_conf": met(lambda: open("/etc/resolv.conf", "rb").close()),
        "sent": {address: met(lambda: send(address)) for address in order["send"]},
        "getaddrinfo": met(lambda: socket.getaddrinfo(order["resolve"], 80)),
    }


KINDS = {"run": run, "ask": ask, "resolve": resolve}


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
