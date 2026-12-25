# SPDX-License-Identifier: Apache-2.0
"""Run a program in another process's network namespace, able to capture there
(P2.7.6, issue #200).

    egress_capture.py PID PROGRAM ARG...

A realm's network namespace belongs to a user namespace this uid made, so a
process outside may enter both without being root. An exec there loses every
capability, so the one a packet capture needs is made ambient first. Where uid 0
is mapped an exec gives them all instead. Either way they are good in those two
namespaces and nowhere else. The mount namespace stays this one: PROGRAM and the
file it writes are the host's, and the realm sees neither.
"""

from __future__ import annotations

import ctypes
import os
import struct
import sys

CLONE_NEWUSER, CLONE_NEWNET = 0x10000000, 0x40000000
CAP_NET_RAW = 13
CAPABILITY_VERSION_3 = 0x20080522
PR_CAP_AMBIENT, PR_CAP_AMBIENT_RAISE = 47, 2

libc = ctypes.CDLL(None, use_errno=True)


def call(name: str, *args: object) -> None:
    if getattr(libc, name)(*args) != 0:
        failed = ctypes.get_errno()
        raise OSError(failed, f"{name}: {os.strerror(failed)}")


def main(pid: str, *program: str) -> None:
    # Both are opened first: from inside the user namespace, `/proc` is another's.
    spaces = [
        (os.open(f"/proc/{pid}/ns/{kind}", os.O_RDONLY | os.O_CLOEXEC), flag)
        for kind, flag in (("user", CLONE_NEWUSER), ("net", CLONE_NEWNET))
    ]
    for fd, flag in spaces:
        call("setns", fd, flag)
    header = struct.pack("Ii", CAPABILITY_VERSION_3, 0)
    raw = 1 << CAP_NET_RAW
    # Effective, permitted and inheritable, for capabilities 0-31 and then 32-63.
    call("capset", header, struct.pack("6I", raw, raw, raw, 0, 0, 0))
    call("prctl", PR_CAP_AMBIENT, PR_CAP_AMBIENT_RAISE, CAP_NET_RAW, 0, 0)
    os.execv(program[0], program)


if __name__ == "__main__":
    main(*sys.argv[1:])
