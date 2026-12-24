# SPDX-License-Identifier: Apache-2.0
"""The realm's app in the accessibility confinement gate (P2.6.12, issue #336).

`test_real_a11y_confinement.py` needs two things in **one** realm: Firefox with
its accessibility bridge live, and the probes that measure the realm's seccomp
filter and Landlock domain. This is the app that is both. It starts Firefox,
waits until the harness has seen the accessibility stack running, and only then
runs `solid-client`'s probes and the ones below beside it.

It is copied into a directory the realm binds, never bound from the checkout
(`a11y_isolation_probe.py` says why), and it decides nothing: every record is
what one call answered, `0` or an errno.

    a11y_confinement_app.py FIREFOX URL -- PROBE-CLIENT [ARG...]
"""

from __future__ import annotations

import fcntl
import json
import os
import signal
import subprocess
import sys
import termios
import time

#: Beneath `$XDG_RUNTIME_DIR`: the harness creates GO, this writes RUNGS.
GO = "a11y-confinement-go"
RUNGS = "a11y-confinement-rungs.json"
#: Or it creates LAST, this makes the harvest's last refusal and writes SEEN.
LAST = "a11y-confinement-last"
SEEN = "a11y-confinement-seen"


def attempt(call) -> int:
    try:
        call()
    except OSError as e:
        return e.errno or -1
    return 0


def close_of(path: str, flags: int):
    return lambda: os.close(os.open(path, flags, 0o600))


def tree(root: str) -> dict[str, int]:
    """What a realm may do inside a hierarchy it was granted for writing.

    `reparent` moves a file between two directories, which is Landlock's
    `REFER` and a rung of its own.
    """
    base = os.path.join(root, f"a11y-confinement-{os.getpid()}")
    one, two = os.path.join(base, "one"), os.path.join(base, "two")
    return {
        "mkdir": attempt(lambda: [os.mkdir(d, 0o700) for d in (base, one, two)]),
        "create": attempt(close_of(f"{one}/f", os.O_CREAT | os.O_EXCL | os.O_WRONLY)),
        "truncate": attempt(close_of(f"{one}/f", os.O_WRONLY | os.O_TRUNC)),
        "unlink": attempt(lambda: os.unlink(f"{one}/f")),
        "recreate": attempt(close_of(f"{one}/g", os.O_CREAT | os.O_EXCL | os.O_WRONLY)),
        "reparent": attempt(lambda: os.rename(f"{one}/g", f"{two}/g")),
    }


def tty_ioctl(path: str) -> int:
    fd = os.open(path, os.O_RDWR)
    try:
        return attempt(lambda: fcntl.ioctl(fd, termios.TCGETS, bytes(64)))
    finally:
        os.close(fd)


def pty_ioctl() -> int:
    def call() -> None:
        ends = os.openpty()
        try:
            for fd in ends:
                fcntl.ioctl(fd, termios.TCGETS, bytes(64))
        finally:
            for fd in ends:
                os.close(fd)

    return attempt(call)


def rungs() -> dict:
    knob = "/proc/self/oom_score_adj"
    return {
        "trees": {
            root: tree(root)
            for root in ("/tmp", os.environ["HOME"], "/dev/shm", os.environ["XDG_RUNTIME_DIR"])
        },
        "proc-write": attempt(close_of(knob, os.O_WRONLY)),
        "proc-truncate": attempt(close_of(knob, os.O_WRONLY | os.O_TRUNC)),
        "null-ioctl": tty_ioctl("/dev/null"),
        "pty-ioctl": pty_ioctl(),
    }


def main(argv: list[str]) -> int:
    split = argv.index("--")
    (firefox, url), client = argv[:split], argv[split + 1 :]
    runtime = os.environ["XDG_RUNTIME_DIR"]

    # The harvest's first sentinel (`denials.SENTINELS`): refused at the
    # shipped default, allowed at `--landlock=off`.
    attempt(lambda: os.listdir("/"))

    browser = subprocess.Popen(
        [firefox, "--profile", os.environ["HOME"], "--no-remote", url]
    )

    def stop(*_: object) -> None:
        browser.terminate()
        sys.exit(0)

    signal.signal(signal.SIGTERM, stop)

    while browser.poll() is None and not os.path.exists(os.path.join(runtime, GO)):
        if os.path.exists(os.path.join(runtime, LAST)):
            # The second one, after everything the harness watched the stack
            # do: a tracer that died on the way recorded the first alone.
            attempt(lambda: os.listdir("/vitrin"))
            attempt(close_of(os.path.join(runtime, SEEN), os.O_CREAT | os.O_WRONLY))
            return browser.wait()
        time.sleep(0.05)
    if browser.returncode is not None:
        return browser.returncode or 1

    # No display for the client: it writes its report before it connects, and
    # a second window over Firefox is not part of the measurement.
    subprocess.run(client, env={**os.environ, "WAYLAND_DISPLAY": "none"}, check=False)
    # Written in place: the app's domain refuses a rename here.
    with open(os.path.join(runtime, RUNGS), "w", encoding="utf-8") as out:
        json.dump({**rungs(), "end": True}, out)

    return browser.wait()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
