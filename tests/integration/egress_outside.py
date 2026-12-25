# SPDX-License-Identifier: Apache-2.0
"""The network outside the realm, for the address-pin gate (P2.7.4, issue #198)
and the ssh-localhost gate (P2.7.6, issue #200).

A process of its own, because it moves itself into namespaces the rest of the
gate has no business in. In a network namespace of its own it may listen on port
53; in a mount namespace of its own `/etc/resolv.conf` can name the DNS server
it runs there. Then it starts the shipped `vitrin-egress-proxy` beside that
server, so the proxy's own C library asks this file what a name leads to. The
core and the realm stay where they were: the core reaches the proxy by the path
of its socket, which no network namespace separates.

It is no part of the product and nothing here is a stand-in for one: a DNS
server, web servers and a namespace are what surrounds the proxy on any host.

    egress_outside.py PROXY SOCKET [--tls=PEM] ADDRESS...

One web server listens on each ADDRESS, all on one port, and answers a request
for `/x` with `ADDRESS /x`, so a page says who served it. The port is one the
kernel chose, or 443 and spoken to over TLS with `--tls`, whose file holds the
key and the certificate: this network namespace is the process's own, so it may
listen there without being root on the host. Orders come one JSON
object a line on stdin, and each has a one-line answer on stdout. The first line
out is `{"port": N}`, unasked.

* `{"zone": {NAME: [ADDRESS, ...]}}`: what the DNS server says from now on.
* `{"start": true}`: start the proxy, and answer once it listens.
* `{"kill": true}`: SIGKILL it.
* `{"seen": true}`: `{"asked": [NAME, ...], "reached": [ADDRESS, ...]}`, every
  question for an IPv4 address so far, and every connection a web server took.
"""

from __future__ import annotations

import ctypes
import fcntl
import json
import os
import pathlib
import socket
import socketserver
import ssl
import struct
import subprocess
import sys
import tempfile
import threading

CLONE_NEWNS, CLONE_NEWUSER, CLONE_NEWNET = 0x00020000, 0x10000000, 0x40000000
MS_BIND, MS_REC, MS_PRIVATE = 0x1000, 0x4000, 0x40000
SIOCSIFFLAGS, IFF_UP = 0x8914, 0x1

#: Where the proxy's C library looks a name up: this file's server, and nobody
#: else, whatever the host has in either file.
RESOLVER = {
    "/etc/resolv.conf": "nameserver 127.0.0.1\noptions timeout:2 attempts:2\n",
    "/etc/nsswitch.conf": "hosts: files dns\n",
}

zone: dict[str, list[str]] = {}
asked: list[str] = []
reached: list[str] = []


def call(name: str, *args: object) -> None:
    libc = ctypes.CDLL(None, use_errno=True)
    if getattr(libc, name)(*args) != 0:
        failed = ctypes.get_errno()
        raise OSError(failed, f"{name}: {os.strerror(failed)}")


def move_outside(files: pathlib.Path) -> None:
    """Into new namespaces, with `lo` up and `RESOLVER` in place."""
    uid, gid = os.getuid(), os.getgid()
    call("unshare", CLONE_NEWUSER | CLONE_NEWNET | CLONE_NEWNS)
    pathlib.Path("/proc/self/setgroups").write_text("deny")
    pathlib.Path("/proc/self/uid_map").write_text(f"0 {uid} 1")
    pathlib.Path("/proc/self/gid_map").write_text(f"0 {gid} 1")
    call("mount", None, b"/", None, ctypes.c_ulong(MS_REC | MS_PRIVATE), None)
    for target, text in RESOLVER.items():
        source = files / os.path.basename(target)
        source.write_text(text)
        call("mount", bytes(source), target.encode(), None, ctypes.c_ulong(MS_BIND), None)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        fcntl.ioctl(sock, SIOCSIFFLAGS, struct.pack("16sH22x", b"lo", IFF_UP))


def answer(query: bytes) -> bytes:
    """The answer to one question (RFC 1035 section 4.1): the zone's addresses for
    type A, nothing of any other type, and NXDOMAIN for a name not in the zone."""
    at, labels = 12, []
    while query[at]:
        labels.append(query[at + 1:at + 1 + query[at]].decode("ascii").lower())
        at += 1 + query[at]
    question = query[12:at + 5]
    name, kind = ".".join(labels), struct.unpack("!H", query[at + 1:at + 3])[0]
    addresses = zone.get(name)
    records = []
    if kind == 1:
        asked.append(name)
        records = [socket.inet_aton(address) for address in addresses or ()]
    # A response, authoritative, recursion desired as asked and available.
    flags = 0x8480 | (query[2] & 1) << 8 | (3 if addresses is None else 0)
    return b"".join([
        query[:2],
        struct.pack("!HHHHH", flags, 1, len(records), 0, 0),
        question,
        # The name as a pointer to the question's, A, IN, a TTL of 0.
        *(b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 0, 4) + record for record in records),
    ])


class Dns(socketserver.BaseRequestHandler):
    def handle(self) -> None:
        query, sock = self.request
        sock.sendto(answer(query), self.client_address)


class Web(socketserver.StreamRequestHandler):
    def handle(self) -> None:
        address = self.server.server_address[0]
        reached.append(address)
        request = self.rfile.readline().decode("latin-1").split(" ")
        if len(request) != 3:  # a tunnel that was opened and closed again
            return
        while self.rfile.readline().strip():
            pass
        page = f"{address} {request[1]}".encode()
        self.wfile.write(
            b"HTTP/1.0 200 OK\r\nContent-Length: %d\r\n\r\n%s" % (len(page), page)
        )


class WebServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    tls: ssl.SSLContext | None = None

    def finish_request(self, request: socket.socket, client_address: object) -> None:
        """On the connection's own thread, so a handshake nobody makes holds up
        no one else."""
        if self.tls is not None:
            request = self.tls.wrap_socket(
                request, server_side=True, do_handshake_on_connect=False
            )
        super().finish_request(request, client_address)

    def handle_error(self, request: object, client_address: object) -> None:
        # A tunnel that was opened and closed again has no handshake.
        if not isinstance(sys.exception(), (ssl.SSLError, ConnectionError)):
            super().handle_error(request, client_address)


def serve(server: socketserver.BaseServer) -> None:
    threading.Thread(target=server.serve_forever, daemon=True).start()


def start(proxy: str, listen: str) -> subprocess.Popen:
    process = subprocess.Popen(
        [proxy, "--listen", listen], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True
    )
    if "listening on" not in process.stdout.readline():
        raise RuntimeError(f"the proxy did not start (exit {process.wait()})")
    return process


def main(proxy: str, listen: str, addresses: list[str]) -> None:
    port = 0
    if addresses[0].startswith("--tls="):
        WebServer.tls = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
        WebServer.tls.load_cert_chain(addresses.pop(0).removeprefix("--tls="))
        port = 443
    with tempfile.TemporaryDirectory() as files:
        # Before there is a second thread: a process with one cannot do it.
        move_outside(pathlib.Path(files))
        serve(socketserver.UDPServer(("127.0.0.1", 53), Dns))
        for address in addresses:
            server = WebServer((address, port), Web)
            port = server.server_address[1]
            serve(server)
        print(json.dumps({"port": port}), flush=True)

        running = None
        try:
            for line in sys.stdin:
                order, reply = json.loads(line), {}
                if "zone" in order:
                    zone.clear()
                    zone.update(order["zone"])
                elif "start" in order:
                    running = start(proxy, listen)
                elif "kill" in order:
                    running.kill()
                    running.wait()
                elif "seen" in order:
                    reply = {"asked": asked, "reached": reached}
                print(json.dumps(reply), flush=True)
        finally:
            if running is not None:
                running.kill()
                running.wait()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3:])
