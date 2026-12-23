# SPDX-License-Identifier: Apache-2.0
"""What a flood, or a disk that stops taking writes, costs the flight recorder.

**Component test, not a gate**: the shipped `vitrind` and a real socket, but
`vitrin-mock-shim` as the realm. GHSA-3fgp-rjxf-j6v6 showed three ways past the
recorder's own limits, and each has a test here:

- refusals alternating between two verbs wrote one line per request;
- stale answers were never folded at all;
- a log that could not be written for about 40 s stayed off until shutdown.

What is asserted for a flood is both halves of the recorder's promise: few
lines, and every use still counted in them.
"""

from __future__ import annotations

import json
import resource
import signal
import time

from harness import MOCK_SHIM, IntegrationTest, capture_when_ready, require_binaries
from harness import whole_realm_grant

require_binaries()

from vitrin_os import messages  # noqa: E402  (needs PYTHONPATH)

#: Frames per flood, and per write to the socket.
FLOOD = 6_000
BATCH = 200

#: Below `enforcement.rs`'s REFUSED_USES_PER_SEC (1024): past that the core
#: closes the connection, so this is the flood that can go on, and the one the
#: recorder has to bound.
USES_PER_SECOND = 900

#: `recorder.rs`'s MAX_RUNS_PER_CONNECTION: two lines per run and second, and
#: one for everything that fits no run.
LINES_PER_SECOND = 2 * 16 + 1


def _flood(conn, frames: list[bytes]) -> float:
    """Send `frames` over and over until FLOOD are sent, as fast as a connection
    may be refused and live; the seconds it took."""
    started = time.monotonic()
    for at in range(0, FLOOD, BATCH):
        time.sleep(max(0.0, started + at / USES_PER_SECOND - time.monotonic()))
        conn._send(b"".join(frames[i % len(frames)] for i in range(at, at + BATCH)))
        conn.sync()
    return time.monotonic() - started


class RefusalFloods(IntegrationTest):
    def _uses(self, core, decision: str) -> tuple[int, int]:
        """(journal lines, uses they account for) with this decision."""
        lines = counted = 0
        for e in core.entries():
            if e["kind"] == "use_refusal_overflow":
                lines, counted = lines + 1, counted + e["repeats"]
            elif e.get("decision") == decision:
                lines += 1
                counted += e["repeats"] if e["kind"] == "use_refusal_summary" else 1
        return lines, counted

    def _assert_bounded(self, core, decision: str, seconds: float, per_second: int) -> None:
        lines, counted = self._uses(core, decision)
        self.assertEqual(counted, FLOOD, "every use is counted, written out or not")
        self.assertLessEqual(
            lines,
            per_second * (int(seconds) + 2),
            f"{FLOOD} uses in {seconds:.1f}s wrote {lines} journal lines",
        )

    def test_alternating_two_refused_verbs_costs_no_more_than_repeating_one(self):
        core = self.core()
        conn = core.connect()
        # Observe only, so both verbs are refused `not_granted`, before any
        # rate limit could apply.
        grant = whole_realm_grant(conn, verbs=("observe",))
        seconds = _flood(
            conn,
            [
                messages.encode_move(grant.pointer.id, x=1, y=1),
                messages.encode_type(grant.text.id, text="x"),
            ],
        )
        conn.close()
        core.terminate()
        # Two runs, each a line when it opens and one per second after.
        self._assert_bounded(core, "refused", seconds, per_second=2)

    def _stale_flood(self, nodes: int):
        core = self.core(command=MOCK_SHIM, args=["--serve", "--animate", "10", "--tree"])
        conn = core.connect()
        grant = whole_realm_grant(conn, verbs=("observe", "actuate.pointer"))
        capture_when_ready(grant)
        # Ten frames and then a still page: an answer judged at another epoch
        # is another answer, so wait for the epoch to stand.
        version, since = None, time.monotonic()
        while time.monotonic() - since < 1.0:
            now = grant.observe_tree().version
            if now != version:
                version, since = now, time.monotonic()
            time.sleep(0.05)
        # Ids no tree has ever held, so every click is judged `gone`.
        seconds = _flood(
            conn,
            [
                messages.encode_click_node(
                    grant.pointer.id, node_id=1_000_000 + n, expected_epoch=0
                )
                for n in range(nodes)
            ],
        )
        conn.close()
        core.terminate()
        return core, seconds

    def test_repeated_stale_answers_are_folded(self):
        core, seconds = self._stale_flood(nodes=1)
        self._assert_bounded(core, "stale", seconds, per_second=1)
        summary = next(
            e
            for e in core.entries()
            if e["kind"] == "use_refusal_summary" and e["decision"] == "stale"
        )
        # The fold still says which act it was and why it was stale.
        self.assertEqual(summary["epoch"]["target"], 1_000_000)
        self.assertEqual(summary["cause"], ["gone"])

    def test_stale_answers_that_never_repeat_are_bounded_too(self):
        core, seconds = self._stale_flood(nodes=FLOOD)
        self._assert_bounded(core, "stale", seconds, per_second=LINES_PER_SECOND)


class FullDisk(IntegrationTest):
    #: Past the recovery burst (8 attempts, 5 s apart), which used to be all
    #: the attempts a run ever got.
    OUTAGE_S = 45.0
    #: One attempt is earned back every 30 s.
    RESUMES_WITHIN_S = 35.0

    def test_the_log_resumes_after_an_outage_longer_than_the_burst(self):
        core = self.core(
            # The limit below raises SIGXFSZ, which kills by default; a full
            # disk raises nothing.
            preexec=lambda: signal.signal(signal.SIGXFSZ, signal.SIG_IGN),
        )
        conn = core.connect()
        grant = whole_realm_grant(conn, verbs=("observe", "actuate.pointer"))
        capture_when_ready(grant)

        def kinds() -> list[str]:
            return [json.loads(x)["kind"] for x in core.recorder.read_text().splitlines() if x]

        def act_until(deadline: float, stop=lambda: False) -> None:
            # An agent at work: the recorder only retries when it has
            # something to record. Moves, because a capture's memfd is a file
            # too and the limit below would refuse it.
            while time.monotonic() < deadline and not stop():
                grant.pointer.move(1, 1)
                time.sleep(0.2)

        soft, hard = resource.prlimit(core.proc.pid, resource.RLIMIT_FSIZE)
        resource.prlimit(core.proc.pid, resource.RLIMIT_FSIZE, (1, hard))
        act_until(time.monotonic() + 1.0)
        size = core.recorder.stat().st_size
        act_until(time.monotonic() + self.OUTAGE_S)
        self.assertEqual(core.recorder.stat().st_size, size, "the outage was not one")

        resource.prlimit(core.proc.pid, resource.RLIMIT_FSIZE, (soft, hard))
        act_until(
            time.monotonic() + self.RESUMES_WITHIN_S,
            stop=lambda: core.recorder.stat().st_size > size,
        )
        self.assertIn(
            "recording_resumed",
            kinds(),
            "the disk takes writes again and the recorder is still off",
        )
        before = len(kinds())
        grant.pointer.move(2, 2)
        self.assertIn("use_decision", kinds()[before:], "and it records what follows")
        conn.close()
