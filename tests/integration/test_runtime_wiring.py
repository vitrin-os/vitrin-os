# SPDX-License-Identifier: Apache-2.0
"""Issue #77's acceptance criteria, against the shipped binary.

Each test here corresponds to a criterion that `cargo test --workspace`
structurally cannot discharge, because the in-process tests build the
runtime by calling `start_realm_in` and never execute `run_session` — the
startup ordering the shipped binary actually uses.

Every test runs under a hard deadline and reaps its cores; see
:class:`harness.IntegrationTest` for why both are load-bearing here.
"""

from __future__ import annotations

import ctypes
import errno
import hashlib
import os
import platform
import shutil
import signal
import struct
import tempfile
import time
import unittest
from collections.abc import Callable

from harness import (
    MOCK_SHIM,
    SUPERVISOR_COMM,
    IntegrationTest,
    await_shims,
    capture_when_ready,
    children_of,
    comm_of,
    require_binaries,
    shims_of,
    whole_realm_grant,
)

require_binaries()

from vitrin_os import errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)


#: `unshare(2)`'s number on the machines this suite runs on. A machine missing
#: here fails the test that needs it, by name, rather than skipping.
UNSHARE_NR = {"x86_64": 272, "aarch64": 97}


def deny_unshare() -> Callable[[], None]:
    """A `preexec` under which every `unshare` the core makes answers `EPERM`.

    That is what a kernel that will not give an unprivileged process a user
    namespace answers, so `vitrind`'s own probe finds this machine below the
    isolation floor. Nothing in the binary is told to pretend: the filter is
    the kernel's, and it outlives the `execve`.

    Everything that allocates happens here, before the fork; the function
    returned only makes the two calls.
    """
    PR_SET_SECCOMP, PR_SET_NO_NEW_PRIVS = 22, 38
    SECCOMP_MODE_FILTER = 2
    RET_ALLOW, RET_ERRNO = 0x7FFF0000, 0x00050000
    # BPF: load `seccomp_data.nr`; if it is `unshare`, fall through to the
    # errno, else jump over it to the allow.
    LD_W_ABS, JMP_JEQ_K, RET_K = 0x20, 0x15, 0x06
    program = b"".join(
        struct.pack("=HBBI", *insn)
        for insn in (
            (LD_W_ABS, 0, 0, 0),
            (JMP_JEQ_K, 0, 1, UNSHARE_NR[platform.machine()]),
            (RET_K, 0, 0, RET_ERRNO | errno.EPERM),
            (RET_K, 0, 0, RET_ALLOW),
        )
    )
    code = ctypes.create_string_buffer(program, len(program))
    # `struct sock_fprog`: an instruction count, then a pointer to them.
    fprog = ctypes.create_string_buffer(
        struct.pack("@HP", len(program) // 8, ctypes.addressof(code))
    )
    prctl = ctypes.CDLL(None, use_errno=True).prctl
    prctl.argtypes = [ctypes.c_int] + [ctypes.c_ulong] * 4
    filter_at = ctypes.addressof(fprog)

    def install(_keep_alive=(code, fprog)) -> None:
        # An unprivileged process may install a filter only once it has given
        # up gaining privileges through `execve`.
        for args in (
            (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0),
            (PR_SET_SECCOMP, SECCOMP_MODE_FILTER, filter_at, 0, 0),
        ):
            if prctl(*args) != 0:
                raise OSError(ctypes.get_errno(), os.strerror(ctypes.get_errno()))

    return install


class EndToEnd(IntegrationTest):
    """**AC1** — an agent drives the shipped binary, start to finish.

    This is also the regression test for issue #77's trap T1, the wedge: if
    a change ever registered the shim socketpair's event source *after* the
    fork, the shim would block on `configure` forever, no frame would ever
    compose, and `observe()` here would never return. Nothing else in the
    repo would notice.
    """

    def test_agent_binds_petitions_captures_and_actuates(self):
        core = self.core()
        conn = core.connect()
        grant = whole_realm_grant(conn)

        first = capture_when_ready(grant)
        self.assertEqual((first.width, first.height), (320, 200))
        self.assertEqual(len(first.raw), first.stride * first.height)

        grant.pointer.click(160, 100)
        grant.text.type("hello from an agent")

        # The mock shim animates, so a later capture must differ. This is
        # what separates "capture returned bytes" from "capture returned
        # *this realm's current* bytes" — a stale cache or a scrubbed
        # buffer would pass the assertions above and fail here.
        time.sleep(0.6)
        second = grant.observe()
        self.assertNotEqual(
            hashlib.sha256(first.raw).hexdigest(),
            hashlib.sha256(second.raw).hexdigest(),
            "two captures of an animating realm must differ; identical bytes mean "
            "capture is serving something other than the live composite",
        )

        conn.close()
        core.terminate()

        kinds = core.kinds()
        for expected in ("run_started", "realm_spawned", "handshake_bound",
                         "petition_requested", "petition_resolved", "run_ended"):
            self.assertIn(expected, kinds, f"flight recorder must record {expected}")

        verbs = {
            e.get("verb") for e in core.entries()
            if e["kind"] == "use_decision" and e.get("decision") == "allowed"
        }
        self.assertLessEqual(
            {"observe", "actuate_pointer", "actuate_text"}, verbs,
            "every capture and actuation must pass the enforcement chokepoint and be "
            f"recorded there; saw {verbs}",
        )


class Shutdown(IntegrationTest):
    """`SIGTERM` ends a session in order at either isolation setting.

    `--isolation=off` starts a thread that repeats a warning. It used to start
    before the core blocked its signals, so `SIGTERM` was delivered to it and
    killed the process: exit status -15, no `run_ended`, realms left as they
    were.
    """

    def _ends_in_order(self, isolation: str) -> None:
        core = self.core(isolation=isolation)
        await_shims(core.pid)
        self.assertEqual(core.terminate(), 0, core.output())
        self.assertEqual(core.kinds()[-1], "run_ended")

    def test_sigterm_with_isolation_on(self):
        self._ends_in_order("default")

    def test_sigterm_with_isolation_off(self):
        self._ends_in_order("off")


class DesignationNeedsTheIsolationFloor(IntegrationTest):
    """**Issue #350** -- `designate_file` is granted only where the realms'
    isolation holds a handed-over file to what was approved (D-058).

    `petitions.rs` holds the rule. What only the shipped binary can show is that
    `run_session` applies it to the isolation this core was started with. Every
    core here has a picker root, so a missing one explains no refusal.
    """

    ASKED = (("designate.file",), ("observe", "designate.file"), ("observe",))

    def _outcomes(self, **isolation: str) -> list[str]:
        root = tempfile.mkdtemp(prefix="vitrin-picker-root-")
        self.addCleanup(shutil.rmtree, root, True)
        core = self.core(picker_root=root, **isolation)
        conn = core.connect()
        outcomes = []
        for verbs in self.ASKED:
            try:
                whole_realm_grant(conn, verbs=verbs)
                outcomes.append("granted")
            except errors.GrantUnsupported:
                outcomes.append("unsupported")
        conn.close()
        core.terminate()
        journaled = [e["outcome"] for e in core.entries() if e["kind"] == "petition_resolved"]
        self.assertEqual(journaled, outcomes, "the journal says what the agent was told")
        return outcomes

    def test_it_is_granted_at_the_shipped_default(self):
        self.assertEqual(self._outcomes(), ["granted", "granted", "granted"])

    def test_it_is_refused_whole_with_isolation_off(self):
        self.assertEqual(
            self._outcomes(isolation="off"), ["unsupported", "unsupported", "granted"]
        )

    def test_it_is_refused_whole_with_landlock_off(self):
        self.assertEqual(
            self._outcomes(landlock="off"), ["unsupported", "unsupported", "granted"]
        )


class ProcessTree(IntegrationTest):
    """**AC2** — the process tree shows core → supervisor → shim.

    Discharges issue #31's first acceptance criterion, which until #77 was
    met by tests only: a running `vitrind` forked nothing at all.

    **Two levels since P2.6.2 (#186), and the middle one is asserted rather
    than skipped over.** At `--isolation=default` -- which is what omitting
    the flag means, and this core omits it -- the process the core forks is
    `vitrin-realm-init`, which stays in the host pid namespace and forks the
    realm's PID 1 (D-037(2): `unshare(CLONE_NEWPID)` does not move the
    caller). Asserting only "a shim is somewhere below" would go green for a
    core that had quietly stopped confining, since an unconfined realm also
    has a shim below it.
    """

    def test_the_realm_is_a_real_forked_child(self):
        core = self.core()
        await_shims(core.pid)  # the fork is asynchronous with the socket
        direct = {pid: comm_of(pid) for pid in children_of(core.pid)}
        self.assertEqual(
            sorted(direct.values()),
            [SUPERVISOR_COMM],
            "at --isolation=default the core's one direct child is the realm's supervisor "
            f"(`vitrin-realm-init`, comm-truncated to {SUPERVISOR_COMM!r}); it forked "
            f"{direct} instead",
        )
        shims = {pid: comm_of(pid) for pid in shims_of(core.pid)}
        self.assertTrue(
            any("mock-shi" in name or "shim" in name for name in shims.values()),
            f"the supervisor must fork a shim; the shims found were {shims}",
        )


class LastWords(IntegrationTest):
    """**Issue #284** -- a realm that dies in bring-up says why, where the
    operator is looking.

    A confined realm writes to a log file instead of the core's terminal, so a
    death before its first picture would leave that terminal with a broken pipe
    and no reason. Here the realm is confined by the shipped core and killed
    from outside, and its one line has to come out of the core. Nothing else
    could put it there: the realm does not hold the core's output.
    """

    LAST_WORDS = "error while loading shared libraries: libgone.so"

    def _wait(self, what: str, met) -> None:
        deadline = time.monotonic() + 15
        while not met():
            self.assertLess(time.monotonic(), deadline, f"timed out waiting for {what}")
            time.sleep(0.05)

    def test_a_realm_killed_in_bring_up_is_explained_by_the_core(self):
        # It says its line and never paints, so it stays in bring-up until it
        # is killed.
        core = self.core(command=MOCK_SHIM, args=["--serve", "--say", self.LAST_WORDS])
        self._wait("the realm's last words", lambda: self.LAST_WORDS in core.realm_output())
        (pid,) = await_shims(core.pid)
        os.kill(pid, signal.SIGKILL)
        self._wait("the realm's exit", lambda: "realm_exited" in core.kinds())
        core.terminate()

        self.assertIn(
            f"    | {self.LAST_WORDS}\n",
            core.output(),
            "the realm died in bring-up and the core did not repeat what it said",
        )


class Enforcement(IntegrationTest):
    """The capability claim: authority is the core's to refuse, not the
    agent's to respect.

    An agent holding an observe-only grant that actuates anyway must be
    refused **by the core**, over the wire — not stopped client-side by the
    SDK, which would make the enforcement story a matter of the agent's
    good manners.
    """

    def test_a_verb_the_grant_never_carried_is_refused(self):
        core = self.core()
        conn = core.connect()
        grant = whole_realm_grant(conn, verbs=("observe",))

        capture_when_ready(grant)  # granted, so this must work

        with self.assertRaises(errors.GrantRefused) as caught:
            grant.pointer.click(100, 100)
        self.assertIsInstance(caught.exception, errors.NotGranted)

        conn.close()
        core.terminate()

        refusals = [
            e for e in core.entries()
            if e["kind"] == "use_decision" and e.get("decision") == "refused"
        ]
        self.assertTrue(
            any(e.get("verb") == "actuate_pointer" for e in refusals),
            f"the refusal must be recorded at the chokepoint; refusals were {refusals}",
        )


class Teardown(IntegrationTest):
    """**AC4** and the shutdown path that used to skip it.

    Grants die with their connection. The core-stops-first case was for a
    while the one close path that dropped the connection table silently,
    leaving a log whose last word on a live grant was `petition_resolved` —
    which cannot distinguish a released grant from one the core lost track
    of.
    """

    def test_closing_a_connection_removes_its_grant_rows(self):
        core = self.core()
        conn = core.connect()
        whole_realm_grant(conn)
        conn.close()
        time.sleep(0.5)
        core.terminate()

        kinds = core.kinds()
        self.assertIn("grant_removed", kinds)
        self.assertIn("connection_teardown", kinds)

    def test_shutdown_tears_down_a_connection_still_holding_a_grant(self):
        core = self.core()
        conn = core.connect()
        whole_realm_grant(conn)
        # The agent never disconnects: the core stops underneath it, which
        # is what SIGTERM on a live session does.
        core.terminate()

        kinds = core.kinds()
        self.assertIn(
            "grant_removed", kinds,
            "a grant live at shutdown must have its end recorded; without it the log "
            f"cannot say whether the core released it or lost it. entries: {kinds}",
        )
        self.assertIn("connection_teardown", kinds)
        self.assertLess(
            kinds.index("connection_teardown"), kinds.index("run_ended"),
            "teardown must land inside the run it belongs to, before the footer",
        )


class SingleCorePerRuntimeTree(IntegrationTest):
    """**AC5** — two cores on one tree: the second refuses.

    The refusal is only half the claim, and the half a lazy test stops at.
    The other half is that the first core is *undamaged* — because the
    failure guarded against is not "two cores ran" but "core B unlinked core
    A's socket and purged the realm directory A's live shim is bound to,
    then bound `core.sock` itself, so new agents reached B while the
    authority they think they hold lived in A".
    """

    def test_the_second_core_refuses_and_leaves_the_first_serving(self):
        first = self.core()
        tree_before = sorted(p.name for p in (first.runtime / "vitrin-0").iterdir())

        second = self.core(runtime_dir=first.runtime, wait=False)
        self.assertNotEqual(
            second.await_exit(timeout=30), 0, "the second core must refuse to start"
        )
        self.assertIn(
            "core.sock.lock", second.output(),
            f"the refusal must name the lock it lost. output: {second.output()}",
        )

        self.assertIsNone(
            first.proc.poll(), "the first core must survive the second's attempt"
        )
        self.assertEqual(
            tree_before,
            sorted(p.name for p in (first.runtime / "vitrin-0").iterdir()),
            "the refused core must leave the running core's runtime tree untouched",
        )

        # The strongest form of "undamaged": it is still serving.
        conn = first.connect()
        capture_when_ready(whole_realm_grant(conn))
        conn.close()


class BootRefusals(IntegrationTest):
    """The two refusals that come before anything else in `run_session`: the
    isolation floor, then the R6 guard, which fails closed on a registry it
    cannot audit.

    Worth an integration test rather than trusting the unit tests: they are
    the refusals a startup-ordering regression would silently skip, and only
    the shipped binary has an exit status.
    """

    def test_a_core_below_the_isolation_floor_exits_non_zero(self):
        """Issue #185's criterion in both halves, on one process (#310): below
        the floor it exits non-zero *and* names the failing probe."""
        refused = self.core(preexec=deny_unshare(), wait=False)
        self.assertEqual(
            refused.await_exit(timeout=30), 1,
            "a core below the isolation floor must say so in its exit status; "
            f"output: {refused.output()}",
        )
        self.assertIn(
            "isolation floor requires `namespaces` and this machine reports "
            f"`restricted-by-policy(errno={errno.EPERM})`",
            refused.output(),
            "the status must be the floor's refusal and not some other failure",
        )
        self.assertFalse(
            refused.socket.exists() or refused.recorder.exists(),
            "a refused core must leave no socket and no log behind",
        )

        # The same command line under the same filter, asking for no
        # confinement: it serves, and ends in order. So the status above is
        # the floor's, not the filter's or this configuration's.
        unconfined = self.core(preexec=deny_unshare(), isolation="off")
        self.assertEqual(unconfined.terminate(), 0, unconfined.output())

    def test_auto_approve_refuses_a_world_readable_registry(self):
        staged = self.core(wait=False)
        staged.terminate()
        staged.principals.chmod(0o644)  # the mode the guard exists to catch

        relaxed = self.core(
            runtime_dir=staged.runtime, wait=False, write_config=False
        )
        self.assertNotEqual(
            relaxed.await_exit(timeout=30), 0,
            "auto-approve must refuse a registry it cannot audit",
        )
        self.assertIn("chmod 600", relaxed.output())


if __name__ == "__main__":
    unittest.main()
