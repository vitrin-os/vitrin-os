# SPDX-License-Identifier: Apache-2.0
"""Issue #46's second half: a hostile peer against a live `vitrind`.

`fuzz/` (this repo's cargo-fuzz workspace) proves the other half in-process:
feed `vitrin-protocol` and `vitrin-ipc` arbitrary bytes and arbitrary fd
counts and assert no panic, no UB, and a round-trip property on whatever the
decoder accepts. That is a *memory-safety* claim, and the zero-I/O crate
split (`docs/PRD.md` Doc 2 §2) is exactly what makes it fuzzable without a
socket.

This module is the *policy* claim `fuzz/` structurally cannot make: given a
real Unix socket and a real forked realm, does the shipped binary actually
kill a misbehaving connection, leave the core and every other connection
undamaged, and keep composing while it does it (P1.2.3's "never block the
compositor loop")? Every test here sends bytes a conformant SDK would never
construct -- that's what `RawPeer` below is for, in place of the ordinary
`harness.Core.connect()` -- and then proves two things, not one: the
hostile connection died, *and* the core is still alive and still serving.

Two disjoint outcomes are asserted on, by design, matching where each
violation is caught:

- **Protocol-level** violations (decoded far enough to name an object and a
  reason: `pre_handshake`, `auth_failed`, `version_unsupported`, a second
  `hello`, a truncated `hello` payload) get a best-effort
  `vitrin_handshake.error` event before the close (`principal.rs`'s
  `handle_message` funnel) -- asserted via `_expect_fatal_error`.
- **Transport-level** violations (a header lying about its own minimum
  size, a declared fd count the protocol cannot express, an fd flood) are
  caught in `vitrin-ipc`, *below* the layer that could ever construct a
  message to attach an error to -- the peer just gets a bare close, and
  that absence is itself the thing under test (`_expect_bare_close`).
"""

from __future__ import annotations

import array
import os
import resource
import signal
import socket
import struct
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

from harness import (
    DEMO_IDENTITY,
    DEMO_TOKEN,
    MOCK_SHIM,
    IntegrationTest,
    capture_when_ready,
    packed_xrgb,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

import vitrin_os  # noqa: E402  (needs PYTHONPATH)
from vitrin_os import errors, messages, protocol, wire  # noqa: E402  (needs PYTHONPATH)

#: `vitrin_handshake` is bound at this fixed object id on every principal
#: connection (protocol/vitrin-v0.xml; `crates/vitrin-core/src/principal.rs`'s
#: `HANDSHAKE_ID`); the SDK's client-facing name for the same constant.
HANDSHAKE_ID = protocol.BOOTSTRAP_OBJECT_ID
#: `vitrin_handshake.error` and `vitrin_principal.bound` are each opcode 0 on
#: their own interface -- coincidence of document order, not a shared code.
ERROR_OPCODE = 0
BOUND_OPCODE = 0


class RawPeer:
    """A bare `AF_UNIX` socket to a core, with no framing discipline of its
    own -- what a hostile client is, by definition.

    Deliberately not `vitrin_os.Transport`: that class is the *conformant*
    peer every other integration test wants, and it has no route to attach
    `SCM_RIGHTS` ancillary data (version 1's principal side never sends an
    fd, so nothing in the SDK needs one) -- exactly the capability the
    fd-spam tests below require. Kept local to this module rather than
    promoted to `harness.py` so "the well-behaved client" and "the raw
    socket a hostile one would use" can never be confused for each other.
    """

    def __init__(self, path: os.PathLike[str] | str) -> None:
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(5.0)
        self.sock.connect(os.fspath(path))
        self._buf = b""

    def send(self, payload: bytes, fds: list[int] | None = None) -> None:
        if fds:
            anc = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", fds).tobytes())]
            self.sock.sendmsg([payload], anc)
        else:
            self.sock.sendall(payload)

    def recv_frame(self, timeout: float = 5.0) -> tuple[int, int, bytes] | None:
        """One `(object_id, opcode, payload)` frame, or `None` on close.

        A close before a complete header, or mid-frame, both collapse to
        `None`: either way, the peer was never handed the frame it might
        have named. Raises `socket.timeout` (a real exception, not `None`)
        if neither a full frame nor a close arrives in time -- the "still
        alive but stuck" case the slow-loris test tells apart from both.
        """
        self.sock.settimeout(timeout)
        while len(self._buf) < wire.HEADER_SIZE:
            chunk = self.sock.recv(4096)
            if not chunk:
                return None
            self._buf += chunk
        object_id, size, opcode, fd_count = wire.unpack_header(self._buf)
        assert fd_count == 0, (
            f"a {ERROR_OPCODE}/{BOUND_OPCODE} handshake-side event never carries an fd, "
            f"got fd_count={fd_count}"
        )
        while len(self._buf) < size:
            chunk = self.sock.recv(4096)
            if not chunk:
                return None
            self._buf += chunk
        payload = self._buf[wire.HEADER_SIZE : size]
        self._buf = self._buf[size:]
        return object_id, opcode, payload

    def expect_bare_close(self, timeout: float = 5.0) -> None:
        """No frame, no event: just gone. See the module docstring for why
        this is the *correct* outcome for a transport-level violation, not
        a missing courtesy.

        A reset is the same close. The kernel reports one when the core hung
        up with bytes of ours still unread, which is how it refuses a
        descriptor without ever taking it.
        """
        try:
            frame = self.recv_frame(timeout)
        except ConnectionResetError:
            return
        if frame is not None:
            raise AssertionError(f"expected a bare close, got a frame instead: {frame!r}")

    def close(self) -> None:
        self.sock.close()

    def __enter__(self) -> "RawPeer":
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()


def _raw_frame(object_id: int, opcode: int, payload: bytes = b"", *, fd_count: int = 0) -> bytes:
    """A frame whose header HONESTLY declares its own size.

    Every hostile property under test here lives in `object_id`, `opcode`,
    `payload` or `fd_count` -- never in a size field that lies about the
    bytes that follow it (that lie is its own dedicated test, built by hand
    in `OversizedLengths`, precisely so it stays the one place a dishonest
    size field appears).
    """
    return wire.pack_header(object_id, wire.HEADER_SIZE + len(payload), opcode, fd_count) + payload


def _send_hello(
    peer: RawPeer,
    *,
    principal_id: int = 2,
    identity: str = DEMO_IDENTITY,
    credential_type: str = "static-token",
    credential: str = DEMO_TOKEN,
    version: int = protocol.PROTOCOL_VERSION,
) -> None:
    peer.send(
        messages.encode_hello(
            version=version,
            principal_id=principal_id,
            identity=identity,
            credential_type=credential_type,
            credential=credential,
        )
    )


def _hello_and_expect_bound(peer: RawPeer, *, principal_id: int = 2) -> str:
    """Send a byte-perfect `hello` and return the `bound` identity.

    Used by the tests below `hello` itself is not the thing under attack
    (a second `hello`, say) to get a real connection to the CONNECTED state
    first, with the ordinary SDK-equivalent bytes.
    """
    _send_hello(peer, principal_id=principal_id)
    frame = peer.recv_frame()
    assert frame is not None, "expected vitrin_principal.bound, got a close"
    object_id, opcode, payload = frame
    assert object_id == principal_id, (
        f"bound must name the principal id hello minted ({principal_id}), got {object_id}"
    )
    assert opcode == BOUND_OPCODE, f"vitrin_principal.bound is opcode {BOUND_OPCODE}, got {opcode}"
    dec = wire.MessageDecoder(payload)
    identity = dec.string(max_bytes=2048)
    dec.finish()
    return identity


def _expect_fatal_error(peer: RawPeer, expected_cls: type) -> "errors.FatalError":
    """Read one frame, assert it is a `vitrin_handshake.error` of
    `expected_cls`, then assert the bare close that follows every fatal
    error (conventions: the connection dies right after).
    """
    frame = peer.recv_frame()
    assert frame is not None, f"expected a {expected_cls.__name__} error event, got a close"
    object_id, opcode, payload = frame
    assert object_id == HANDSHAKE_ID, (
        f"vitrin_handshake.error always arrives on object {HANDSHAKE_ID}, got {object_id}"
    )
    assert opcode == ERROR_OPCODE, f"vitrin_handshake.error is opcode {ERROR_OPCODE}, got {opcode}"
    dec = wire.MessageDecoder(payload)
    cited_object = dec.uint()
    code = dec.uint()
    message = dec.string(max_bytes=1024)
    dec.finish()
    exc = errors.fatal_error_by_code(cited_object, code, message)
    assert isinstance(exc, expected_cls), f"expected {expected_cls.__name__}, got {exc!r}"
    peer.expect_bare_close()
    return exc


def _assert_core_survives(core) -> None:
    """The other half of every acceptance criterion in this module: not
    just "the hostile connection died" but "the core is undamaged" --
    proven by actually serving a fresh, legitimate connection afterward,
    not merely by the absence of a crash.
    """
    assert core.proc.poll() is None, "the core process must not crash on a hostile peer"
    conn = core.connect()
    try:
        capture_when_ready(whole_realm_grant(conn))
    finally:
        conn.close()


class PreHandshakeGarbage(IntegrationTest):
    """AC: "pre-handshake garbage: connection killed, core alive"."""

    def test_non_hello_first_frame_is_refused(self):
        core = self.core()
        with RawPeer(core.socket) as peer:
            # object_id=99, opcode=7: neither is defined anywhere. `dispatch`
            # reads the connection's phase before it ever consults the object
            # table, so this never gets far enough to be `invalid_object` or
            # `invalid_opcode` -- ANY traffic here is `pre_handshake`, whatever
            # it names.
            peer.send(_raw_frame(99, 7))
            exc = _expect_fatal_error(peer, errors.PreHandshake)
            self.assertEqual(exc.object_id, 99, "pre_handshake cites the object the garbage named")
        _assert_core_survives(core)

    def test_a_byte_perfect_request_for_the_wrong_phase_is_also_refused(self):
        """Even a real, correctly-encoded `vitrin_principal.get_realm` is
        `pre_handshake` before `hello` -- there is no message shape that
        skips authentication by arriving early for a *later* phase.
        """
        core = self.core()
        with RawPeer(core.socket) as peer:
            # object 5 is not HANDSHAKE_ID, so this is refused before the
            # payload is even decoded as anything -- get_realm's opcode (0)
            # deliberately collides with hello's, and the object id is what
            # tells them apart in `dispatch`.
            peer.send(messages.encode_get_realm(5, realm_id=2, name="realm-0"))
            exc = _expect_fatal_error(peer, errors.PreHandshake)
            self.assertEqual(exc.object_id, 5)
        _assert_core_survives(core)


class CredentialAndVersion(IntegrationTest):
    """The rest of the handshake state machine a hostile `hello` can hit --
    not named in #46's three bullets verbatim, but the same funnel, and
    cheap regression coverage for `principal.rs` at the wire.
    """

    def test_bad_credential_is_refused_uniformly(self):
        core = self.core()
        with RawPeer(core.socket) as peer:
            _send_hello(peer, credential=DEMO_TOKEN[:-1] + ("b" if DEMO_TOKEN[-1] != "b" else "c"))
            exc = _expect_fatal_error(peer, errors.AuthFailed)
            # Cause-uniform on the wire (conventions 5.2): the message text
            # must never leak *why* -- unknown identity and bad token alike.
            self.assertEqual(exc.wire_message, "authentication refused")
            self.assertEqual(exc.object_id, HANDSHAKE_ID)
        _assert_core_survives(core)

    def test_unsupported_version_is_refused(self):
        core = self.core()
        with RawPeer(core.socket) as peer:
            _send_hello(peer, version=protocol.PROTOCOL_VERSION + 41)
            exc = _expect_fatal_error(peer, errors.VersionUnsupported)
            # Downgrade is refusal, not negotiation: no supported-version
            # hint anywhere in the message text.
            self.assertNotIn(str(protocol.PROTOCOL_VERSION), exc.wire_message)
        _assert_core_survives(core)

    def test_second_hello_is_refused(self):
        core = self.core()
        with RawPeer(core.socket) as peer:
            identity = _hello_and_expect_bound(peer, principal_id=2)
            self.assertEqual(identity, DEMO_IDENTITY)
            _send_hello(peer, principal_id=3)  # legal exactly once
            exc = _expect_fatal_error(peer, errors.InvalidOpcode)
            self.assertEqual(exc.object_id, HANDSHAKE_ID)
        _assert_core_survives(core)


class OversizedLengths(IntegrationTest):
    """AC: "oversized lengths: connection killed, core alive".

    Split across the two layers that each own one half of "oversized":
    `vitrin-protocol` (a frame that is internally too short for the message
    its opcode claims) and `vitrin-ipc` (a header whose own size field is
    below the 8-byte minimum, before any message is even in play). A u16
    `size` field cannot express a length *above* 65535 (`MAX_MESSAGE_SIZE`
    is defined as exactly that ceiling) -- the whole point of picking it --
    so there is no wire encoding of "declared length too large" to craft;
    the two tests below are the length lies the wire format actually admits.
    """

    def test_truncated_hello_payload_is_refused_as_oversized(self):
        """A `hello` frame whose header size is internally consistent (the
        transport hands the protocol decoder exactly as many bytes as it
        declares) but too short to hold every field `hello` requires.
        Caught in `vitrin-protocol`, so it *is* a message the state machine
        can name -- hence a real `error` event, unlike the transport-level
        case below.
        """
        core = self.core()
        with RawPeer(core.socket) as peer:
            # version (u32) only; hello also needs principal (new_id) and
            # three length-prefixed strings. Genuinely truncated, not just
            # short-valued.
            payload = (1).to_bytes(4, "little")
            peer.send(_raw_frame(HANDSHAKE_ID, messages.OP_HELLO, payload))
            exc = _expect_fatal_error(peer, errors.Oversized)
            self.assertEqual(exc.object_id, HANDSHAKE_ID)
        _assert_core_survives(core)

    def test_undersized_size_field_is_dropped_at_the_transport_layer(self):
        """The header's OWN `size` claims fewer than the 8 bytes a header
        always occupies -- caught in `vitrin-ipc`'s frame reassembly,
        strictly below the layer that could name a message to attach an
        `error` event to. Sent as the connection's first bytes: this check
        runs before the handshake phase is even consulted.
        """
        core = self.core()
        with RawPeer(core.socket) as peer:
            peer.send(wire.pack_header(HANDSHAKE_ID, 4, 0, 0))  # size=4 < HEADER_SIZE=8
            peer.expect_bare_close()
        _assert_core_survives(core)


class FdSpam(IntegrationTest):
    """AC: "fd spam: connection killed, core alive".

    Both variants are transport-level (`vitrin-ipc`), like the undersized
    header above: an fd-passing violation is judged from the header byte
    and the kernel's ancillary-data delivery alone, with no message
    decoded yet to name in an `error` event.
    """

    def test_header_declaring_two_fds_is_dropped(self):
        """Protocol v0 allows at most one fd per message (`fd_count` is 0 or
        1, the P1.1.2 codegen constraint); a header claiming 2 is refused on
        the header byte alone, before any fds are even matched.
        """
        core = self.core()
        with RawPeer(core.socket) as peer:
            peer.send(_raw_frame(HANDSHAKE_ID, 0, fd_count=2))
            peer.expect_bare_close()
        _assert_core_survives(core)

    def test_fd_flood_exceeds_the_unclaimed_cap_and_is_dropped(self):
        """More fds arrive than any frame has claimed, well past
        `MAX_UNCLAIMED_FDS` (8) -- the fd-bomb `vitrin-ipc`'s own docs name
        directly. Sent as a single `sendmsg` alongside one padding byte
        (some `AF_UNIX` stacks are fussy about a zero-length regular
        payload riding with `SCM_RIGHTS`); the payload byte is far short of
        a complete header, so no frame is ever in play to claim any of them.
        """
        core = self.core()
        devnull_fds = [os.open("/dev/null", os.O_RDONLY) for _ in range(16)]
        try:
            with RawPeer(core.socket) as peer:
                peer.send(b"\x00", fds=devnull_fds)
                peer.expect_bare_close()
        finally:
            for fd in devnull_fds:
                try:
                    os.close(fd)
                except OSError:
                    pass
        _assert_core_survives(core)


class SlowLorisFramingDoesNotStallOtherClients(IntegrationTest):
    """AC: "...frame timing unaffected" -- the one criterion the other
    classes above cannot exercise, because they all resolve (with an error
    or a bare close) in one round trip. A slow-loris peer resolves in NO
    round trips: it opens a connection and a frame, then simply never
    finishes sending it. Per P1.2.3 the core must go on servicing every
    OTHER connection regardless -- proven the same way `test_runtime_wiring
    .EndToEnd` proves an animating realm is live: two captures a fraction of
    a second apart must differ.
    """

    def test_a_stalled_partial_frame_does_not_stall_a_live_agent(self):
        core = self.core()
        conn = core.connect()
        grant = whole_realm_grant(conn)
        first = capture_when_ready(grant)

        with RawPeer(core.socket) as hostile:
            # The first 4 of `hello`'s ~20+ required bytes: enough for the
            # transport to know a frame is coming, never enough to complete
            # one. This socket is simply abandoned mid-frame for the rest of
            # the test -- exactly what a stalled/hostile peer looks like on
            # the wire, and never a valid EOF the transport could resolve
            # early.
            complete_hello = messages.encode_hello(
                version=protocol.PROTOCOL_VERSION,
                principal_id=2,
                identity=DEMO_IDENTITY,
                credential_type="static-token",
                credential=DEMO_TOKEN,
            )
            hostile.send(complete_hello[:4])

            # Long enough for the mock shim (which animates independently of
            # any observer, see harness.ANIMATE_FRAMES) to have painted a
            # different frame; short enough not to make this suite slow.
            time.sleep(0.6)
            second = grant.observe()
            self.assertNotEqual(
                first.raw,
                second.raw,
                "a live connection must keep receiving fresh frames while an "
                "unrelated peer sits with an incomplete frame in flight -- "
                "the compositor loop must never block on it",
            )
            self.assertIsNone(
                core.proc.poll(), "the core must stay up throughout the stall"
            )

        conn.close()


class FloodDoesNotStallTheCore(IntegrationTest):
    """GHSA-m327-vrg8-qjjc: a peer that never stops *writing*.

    The slow-loris above sends too little; this peer sends as fast as the
    socket takes it. The core used to read one connection until it was empty,
    so such a peer kept the whole single-threaded core inside its own receive
    loop: no other client, no input, no timer, no signal, and so no dead-man
    switch either.

    Component tests, like the rest of this module: the flooding shim is
    `vitrin-mock-shim --flood`, confined in a real realm by the shipped core.
    No honest shim floods, so there is no real app to use in its place.
    """

    #: Unflooded this takes milliseconds; flooded it used to take as long as
    #: the flood lasted, which here is until the core exits. Generous, because
    #: CI runners are slow and the two cases are nowhere near each other.
    ANSWER_WITHIN_S = 5.0

    def _flooded_core(self, kind: str):
        return self.core(
            shim=MOCK_SHIM, command=MOCK_SHIM, args=["--serve", "--flood", kind]
        )

    def _assert_a_newcomer_is_answered(self, core) -> None:
        with RawPeer(core.socket) as peer:
            started = time.monotonic()
            _send_hello(peer)
            try:
                frame = peer.recv_frame(self.ANSWER_WITHIN_S)
            except socket.timeout:
                self.fail(
                    f"an honest client got no answer in {self.ANSWER_WITHIN_S}s while "
                    "another peer was flooding the core"
                )
            self.assertIsNotNone(frame, "the core closed an honest connection")
            self.assertEqual(frame[:2], (2, BOUND_OPCODE))
            self.assertLess(time.monotonic() - started, self.ANSWER_WITHIN_S)

    def _await_entry(self, core, kind: str) -> dict:
        deadline = time.monotonic() + self.ANSWER_WITHIN_S
        while time.monotonic() < deadline:
            for entry in core.entries():
                if entry["kind"] == kind:
                    return entry
            time.sleep(0.02)
        self.fail(
            f"no `{kind}` entry within {self.ANSWER_WITHIN_S}s; journal: {core.kinds()}"
        )

    def test_a_flooding_realm_starves_neither_clients_nor_the_dead_man_switch(self):
        """`damage` without end breaks no rule, so this flood never stops and
        the realm is never killed: only the receive budget protects the core.

        SIGUSR1 stands in for the completed hold-Esc chord exactly as in
        `test_real_deadman.py`, and is the right stand-in for *this* claim:
        it is one more source on the loop the flood was starving.
        """
        core = self._flooded_core("damage")
        time.sleep(1.0)  # let the shim paint its frame and start writing
        for _ in range(3):
            self._assert_a_newcomer_is_answered(core)

        os.kill(core.pid, signal.SIGUSR1)
        self._await_entry(core, "dead_man_triggered")

        self._assert_a_newcomer_is_answered(core)
        self.assertNotIn("realm_died", core.kinds(), "writing fast is not a violation")
        self.assertIsNone(core.proc.poll(), "the core must stay up")

    def test_commits_without_waiting_end_at_a_bound(self):
        """Every `commit` obliges the core to a `frame_done`. A shim that
        never waits is owed more and more, so it is closed by name."""
        core = self._flooded_core("commit")
        died = self._await_entry(core, "realm_died")
        self.assertEqual(died["cause"], "connection_fault")
        self._assert_a_newcomer_is_answered(core)
        core.terminate()
        self.assertIn("resource_exhausted: unanswered-commit cap", core.output())

    def test_a_peer_the_core_threw_out_cannot_keep_writing(self):
        """An unauthenticated peer's first frame is already fatal. What it
        sends after that must not be read at all."""
        core = self.core()
        block = _raw_frame(99, 7) * 8192
        cut_off = threading.Event()

        def flood(peer: RawPeer) -> None:
            give_up = time.monotonic() + 3 * self.ANSWER_WITHIN_S
            try:
                while time.monotonic() < give_up:
                    peer.sock.sendall(block)
            except OSError:
                cut_off.set()

        with RawPeer(core.socket) as hostile:
            # Several writers, so that the socket does not run empty whenever
            # one of them is descheduled. The frames are all the same 8 bytes,
            # so it does not matter how the blocks interleave.
            writers = [
                threading.Thread(target=flood, args=(hostile,), daemon=True) for _ in range(4)
            ]
            for writer in writers:
                writer.start()
            self.assertTrue(
                cut_off.wait(self.ANSWER_WITHIN_S),
                "the core went on reading a connection it had already closed",
            )
            for writer in writers:
                writer.join()
        self._assert_a_newcomer_is_answered(core)
        _assert_core_survives(core)


def _lingering_socket(seconds: int) -> tuple[socket.socket, socket.socket]:
    """A TCP socket whose last `close` sleeps for `seconds`, and its peer.

    `SO_LINGER` plus data the peer never reads. The peer has to stay open:
    once it closes, the connection is reset and there is nothing to wait for.
    """
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        sender = socket.create_connection(listener.getsockname())
        peer, _ = listener.accept()
    sender.setblocking(False)
    try:
        while True:
            sender.send(b"x" * 65536)
    except BlockingIOError:
        pass
    sender.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, seconds))
    return sender, peer


class SlowToCloseDescriptorDoesNotStallTheCore(IntegrationTest):
    """GHSA-324v-j43p-g446: a descriptor that is slow to *close*.

    The core refused such descriptors correctly, and refusing one closes it.
    `close(2)` then slept on the core's only thread for as long as the sender
    had asked for: no client, no realm, no input, no SIGTERM and no dead-man
    switch.

    Component tests, like the rest of this module; the hostile shim is
    `vitrin-mock-shim --linger`, confined in a real realm.
    """

    #: What the descriptor asks for, and what the core is allowed to take. Far
    #: apart, so a slow runner cannot be mistaken for a blocked core.
    LINGER_S = 30
    ANSWER_WITHIN_S = 5.0

    def _assert_still_served(self, core) -> None:
        with RawPeer(core.socket) as peer:
            _send_hello(peer)
            try:
                frame = peer.recv_frame(self.ANSWER_WITHIN_S)
            except socket.timeout:
                self.fail(f"no answer in {self.ANSWER_WITHIN_S}s: the core is blocked in close(2)")
            self.assertIsNotNone(frame, "the core closed an honest connection")
            self.assertEqual(frame[:2], (2, BOUND_OPCODE))

    def _assert_sigterm_ends_it(self, core) -> None:
        started = time.monotonic()
        core.terminate()
        self.assertLess(time.monotonic() - started, self.ANSWER_WITHIN_S)

    def _send_lingering(self, core, first: bytes, rest: bytes, fd_count: int = 1) -> RawPeer:
        """Attach a lingering socket (after `fd_count - 1` ordinary ones) to
        `first`, then send `rest`, leaving the core the last holder."""
        sender, far_end = _lingering_socket(self.LINGER_S)
        self.addCleanup(far_end.close)
        padding = [os.open("/dev/null", os.O_RDONLY) for _ in range(fd_count - 1)]
        peer = RawPeer(core.socket)
        self.addCleanup(peer.close)
        peer.send(first, fds=[*padding, sender.fileno()])
        # The message in flight, or the core, holds it now: not a last close.
        sender.close()
        for fd in padding:
            os.close(fd)
        if rest:
            time.sleep(0.2)
            try:
                peer.send(rest)
            except BrokenPipeError:
                pass  # refused on the first half already
        return peer

    def test_a_refused_descriptor(self):
        """No hello, no credential: one frame that declares no descriptor and
        carries one."""
        core = self.core()
        frame = _raw_frame(HANDSHAKE_ID, 0)
        peer = self._send_lingering(core, frame[:4], frame[4:])
        peer.expect_bare_close(self.ANSWER_WITHIN_S)
        self._assert_still_served(core)
        self._assert_sigterm_ends_it(core)

    def test_a_descriptor_past_what_one_message_may_carry(self):
        """The kernel closes what the receive buffer has no room for, inside
        `recvmsg`, on the receiving thread. So there has to be room."""
        core = self.core()
        peer = self._send_lingering(core, b"\x00", b"", fd_count=16)
        peer.expect_bare_close(self.ANSWER_WITHIN_S)
        self._assert_still_served(core)
        self._assert_sigterm_ends_it(core)

    def test_a_legal_buffer_from_a_confined_realm(self):
        """`attach(kind=dmabuf)` and `commit` break no rule, so the realm lives
        on and could do this again and again."""
        core = self.core(
            shim=MOCK_SHIM, command=MOCK_SHIM, args=["--serve", "--linger", str(self.LINGER_S)]
        )
        time.sleep(1.5)  # let the shim paint its frame and commit the buffer
        self._assert_still_served(core)
        os.kill(core.pid, signal.SIGUSR1)
        deadline = time.monotonic() + self.ANSWER_WITHIN_S
        while "dead_man_triggered" not in core.kinds():
            self.assertLess(time.monotonic(), deadline, "the dead-man switch did not fire")
            time.sleep(0.02)
        self.assertNotIn("realm_died", core.kinds())
        self._assert_sigterm_ends_it(core)


class IdleConnectionsDoNotExhaustTheCore(IntegrationTest):
    """GHSA-xc7x-6cpc-v8rx: descriptors spent on peers that never said who
    they are.

    Each connection cost the core two descriptors, plus up to eight attached
    to a frame that never completes, and nothing limited how many there were.
    With the table full, the next buffer of an innocent realm could not be
    received. The core took that for an fd bomb and killed the realm. The
    listener meanwhile spun on the connections it could not accept.

    Component tests, like the rest of this module: the innocent realms run
    `vitrin-mock-shim`. What is under attack is the core's own table, and the
    shim's part is only to send one descriptor per frame, as any shim does.
    """

    #: The usual soft limit, set here so the result does not depend on the
    #: machine: containers often start with a million.
    CORE_NOFILE = 1024

    def _core(self, **kwargs: object):
        soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
        self.addCleanup(resource.setrlimit, resource.RLIMIT_NOFILE, (soft, hard))
        resource.setrlimit(resource.RLIMIT_NOFILE, (self.CORE_NOFILE, hard))
        core = self.core(**kwargs)
        # The core has its limit. This process plays the attacker and needs
        # more descriptors than its victim.
        resource.setrlimit(resource.RLIMIT_NOFILE, (min(8192, hard), hard))
        return core

    def _log_path(self) -> str:
        fd, path = tempfile.mkstemp(prefix="vitrin-exhaustion-")
        os.close(fd)
        self.addCleanup(os.unlink, path)
        return path

    @staticmethod
    def _open_fds(core) -> int:
        return len(os.listdir(f"/proc/{core.pid}/fd"))

    def _connect(self, core, fds: list[int] | None = None) -> socket.socket | None:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.setblocking(False)
        try:
            sock.connect(os.fspath(core.socket))
            if fds:
                socket.send_fds(sock, [b"\0\0\0\0"], fds)  # half a header
        except OSError:
            sock.close()
            return None
        self.addCleanup(sock.close)
        return sock

    def test_innocent_realms_outlive_a_full_house(self):
        core = self._core(
            animate=1_000_000, realms=("realm-1", "realm-2"), log_file=self._log_path()
        )
        time.sleep(1.0)
        devnull = [os.open("/dev/null", os.O_RDONLY) for _ in range(8)]
        for fd in devnull:
            self.addCleanup(os.close, fd)
        held: list[socket.socket] = []
        peak = 0
        answered = 0
        deadline = time.monotonic() + 6.0
        next_honest = time.monotonic() + 1.0
        while time.monotonic() < deadline:
            # Fill fast, then top up exactly, which is what makes the next
            # buffer of a realm the one that does not fit.
            used = self._open_fds(core)
            peak = max(peak, used)
            if used < self.CORE_NOFILE:
                room = self.CORE_NOFILE - used
                sock = self._connect(core, devnull if room > 32 else devnull[: room % 2])
                if sock is not None:
                    held.append(sock)
            for sock in held[:-900]:
                sock.close()
            held = held[-900:]
            if time.monotonic() >= next_honest:
                next_honest += 1.0
                with RawPeer(core.socket) as peer:
                    _send_hello(peer)
                    try:
                        answered += peer.recv_frame(1.0) is not None
                    except (socket.timeout, ConnectionError):
                        pass
            time.sleep(0.001)
        self.assertNotIn(
            "realm_died",
            core.kinds(),
            f"a realm paid for somebody else's connections (core peaked at {peak} descriptors)",
        )
        self.assertLess(peak, self.CORE_NOFILE // 2, "the realms' share of the table was taken")
        self.assertGreaterEqual(answered, 4, "honest principals were shut out by silent ones")
        _assert_core_survives(core)

    def test_a_backlog_nobody_can_accept_does_not_spin_the_core(self):
        """The limit is set below what the core already has open, so every
        `accept` fails while connections wait: the state the listener used to
        spin in."""
        log = self._log_path()
        core = self._core(animate=1, log_file=log)  # one frame, painted before the squeeze
        time.sleep(1.0)
        original = resource.prlimit(core.pid, resource.RLIMIT_NOFILE)
        resource.prlimit(core.pid, resource.RLIMIT_NOFILE, (3, original[1]))
        for _ in range(8):
            self._connect(core)

        def cpu_seconds() -> float:
            with open(f"/proc/{core.pid}/stat") as stat:
                fields = stat.read().rsplit(")", 1)[1].split()
            return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")

        cpu, size = cpu_seconds(), os.path.getsize(log)
        time.sleep(2.0)
        cpu, size = cpu_seconds() - cpu, os.path.getsize(log) - size
        resource.prlimit(core.pid, resource.RLIMIT_NOFILE, original)
        self.assertLess(cpu, 0.5, "the core spun on a connection it could not accept")
        self.assertLess(size, 64 * 1024, "the core flooded its log")
        # Nobody has to poke it: once there is room it listens again.
        _assert_core_survives(core)


class RefusedUsesDoNotStallTheCore(IntegrationTest):
    """GHSA-27vv-7chx-fj7h: uses that are judged and never performed.

    A use outside a `node:` grant's subtree, and a stale `click_node`, spend
    no token of the grant's event rate. Each used to walk the realm's whole
    tree for its answer, so a client holding one approved grant at one event
    per second kept the core busy for as long as it liked.

    Component tests, like the rest of this module: the large tree comes from
    `vitrin-mock-shim --wide-tree`, confined in a real realm by the shipped
    core.
    """

    NODES = 20_000
    #: What one honest `sync` may take while the flood runs. Generous for a
    #: slow runner; the unfixed core answers none in this time.
    ANSWER_WITHIN_S = 5.0

    def _core_with_a_wide_tree(self):
        core = self.core(
            shim=MOCK_SHIM,
            command=MOCK_SHIM,
            args=["--serve", "--seat", "--wide-tree", str(self.NODES)],
        )
        victim = core.connect()
        grant = whole_realm_grant(victim)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            try:
                root = grant.observe_tree().tree.root
            except errors.NoSurface:
                root = None
            if root is not None:
                return core, victim, root.id
            time.sleep(0.05)
        self.fail("the realm's tree never arrived")

    def _flood_and_probe(self, core, victim, attacker, one: bytes) -> None:
        """Write `one` without pause on `attacker` while `victim` syncs, and
        require both: the victim is answered, and the attacker is thrown out
        by name."""
        sock = attacker._transport._sock
        sock.settimeout(None)
        block = one * (65536 // len(one))
        cut_off = threading.Event()

        def write() -> None:
            try:
                while True:
                    sock.sendall(block)
            except OSError:
                cut_off.set()

        def drain() -> None:
            # Read everything, so the slow-reader rule is not what ends this.
            try:
                while sock.recv(1 << 16):
                    pass
            except OSError:
                pass

        threads = [threading.Thread(target=t, daemon=True) for t in (write, drain)]
        victim._transport._sock.settimeout(self.ANSWER_WITHIN_S)
        for thread in threads:
            thread.start()
        waits = []
        try:
            for _ in range(10):
                started = time.monotonic()
                try:
                    victim.sync()
                except (OSError, errors.VitrinError) as exc:
                    self.fail(f"an honest client's sync failed during the flood: {exc!r}")
                waits.append(time.monotonic() - started)
                self.assertLess(waits[-1], self.ANSWER_WITHIN_S)
            print(f"[refused-uses] worst honest sync: {max(waits) * 1e3:.1f} ms", flush=True)
            self.assertTrue(
                cut_off.wait(self.ANSWER_WITHIN_S),
                "a client flooding refused uses kept its connection",
            )
            victim.sync()
            self.assertIsNone(core.proc.poll(), "the core must stay up")
        finally:
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass  # the core closed it first
            for thread in threads:
                thread.join(5)
        core.terminate()
        self.assertIn("resource_exhausted: refused-use ceiling exceeded", core.output())

    def test_uses_outside_a_node_grant_starve_nobody(self):
        core, victim, root = self._core_with_a_wide_tree()
        attacker = core.connect()
        # Text needs the tree's one focused node inside the subtree. This
        # tree has none, so every `type` is out of scope, whatever the node.
        grant = attacker.request_grant(
            resource=f"node:{root}",
            verbs=("actuate.pointer", "actuate.text"),
            max_event_rate=1,
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()
        self._flood_and_probe(
            core, victim, attacker, messages.encode_type(grant.text.id, text="x")
        )

    def test_stale_clicks_starve_nobody(self):
        core, victim, _root = self._core_with_a_wide_tree()
        attacker = core.connect()
        grant = attacker.request_grant(
            verbs=("actuate.pointer",),
            max_event_rate=1,
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()
        # An id no tree holds, at an epoch the view has had: always stale.
        click = messages.encode_click_node(
            grant.pointer.id, node_id=4_000_000_000, expected_epoch=1
        )
        self._flood_and_probe(core, victim, attacker, click)


#: The rows at the top of the view that are the core's own (`consent::TRUST_BAND_HEIGHT`).
TRUST_BAND_ROWS = 8


class NodeCapturesCostWhatTheViewCosts(IntegrationTest):
    """GHSA-jp3x-2f3c-w6p2: what an app's tree says does not price a capture.

    A capture under a `node:` grant is redacted outside the granted subtree's
    rectangles. The core used to mark every pixel of every rectangle, so an app
    whose tree is 65,536 nodes, each as large as the view, made one admitted
    capture hold the core for seconds. The rate limit counts captures.

    A component test: the tree comes from `vitrin-mock-shim --wide-tree`,
    confined in a real realm by the shipped core.
    """

    NODES = 65_536
    #: The advisory's size. The unfixed release build took 1 s a capture here.
    SIZE = "1920x1080"

    def test_overlapping_nodes_do_not_price_a_capture(self):
        core = self.core(
            size=self.SIZE,
            shim=MOCK_SHIM,
            command=MOCK_SHIM,
            args=["--serve", "--seat", "--wide-tree", str(self.NODES)],
        )
        whole = whole_realm_grant(core.connect())
        deadline = time.monotonic() + 60
        root = None
        while root is None:
            self.assertLess(time.monotonic(), deadline, "the realm's tree never arrived")
            try:
                root = whole.observe_tree().tree.root
            except errors.NoSurface:
                pass
            time.sleep(0.05)
        scoped = core.connect().request_grant(
            resource=f"node:{root.id}",
            verbs=("observe",),
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()

        def timed(grant):
            started = time.monotonic()
            frame = grant.observe()
            pixels = packed_xrgb(frame)
            # The band the core keeps for itself is not the app's, so no node
            # covers it and a scoped capture shows it black.
            return time.monotonic() - started, pixels[TRUST_BAND_ROWS * frame.width * 4 :]

        # Until the view is recomposed the scoped capture is black, whole.
        _, reference = timed(whole)
        while timed(scoped)[1] != reference:
            self.assertLess(time.monotonic(), deadline, "the granted subtree is the whole "
                            "surface, and its capture never became the whole view")
            time.sleep(0.05)
            _, reference = timed(whole)
        plain = min(timed(whole)[0] for _ in range(5))
        took = min(timed(scoped)[0] for _ in range(5))
        print(f"[node-capture-cost] whole realm {plain * 1e3:.1f} ms, "
              f"node: over {self.NODES} full-view nodes {took * 1e3:.1f} ms", flush=True)
        # One more pass over the pixels, and each rectangle once.
        self.assertLess(took, 4 * plain + 0.3)
        core.terminate()


class HeavyTreesDoNotStallTheCore(IntegrationTest):
    """GHSA-xw4h-mw8h-qx9r: semantic trees that are cheap to send and dear to read.

    A `push_tree` is 20 bytes and a descriptor. The core used to read the tree
    behind it at once, on its only thread, and keep it until a commit that need
    not come: a few hundred bytes stopped every other client for seconds and
    held gigabytes.

    Component tests, like the rest of this module; the hostile shim is
    `vitrin-mock-shim --heavy-trees`, confined in a real realm. Every tree it
    sends is within the format's bounds and exactly at two of them (nodes, and
    properties in all), so none is refused.
    """

    #: One such tree costs tens of milliseconds to read in a release build and
    #: far more in a debug one. A core that reads them on its loop needs many
    #: times this for what each test sends.
    ANSWER_WITHIN_S = 2.0
    #: What the core may spend on trees nobody committed, and everything else
    #: these seconds hold. Reading 60 of them takes over 3 s in a release
    #: build, however well the reading is spread out.
    CPU_WITHIN_S = 2.0

    def _heavy_core(self, how: str, count: int = 1):
        # A log file, not the harness's pipe: the core logs two lines for each
        # client `_slowest_answer` sends, more than a pipe holds.
        logs = tempfile.TemporaryDirectory()
        self.addCleanup(logs.cleanup)
        return self.core(
            shim=MOCK_SHIM,
            command=MOCK_SHIM,
            args=["--serve", "--heavy-trees", how, str(count)],
            log_file=os.path.join(logs.name, "core.log"),
        )

    def _slowest_answer(self, core, for_s: float) -> float:
        """The longest a new client waited for `bound`, over `for_s` seconds."""
        slowest = 0.0
        until = time.monotonic() + for_s
        while time.monotonic() < until:
            with RawPeer(core.socket) as peer:
                started = time.monotonic()
                _send_hello(peer)
                try:
                    frame = peer.recv_frame(60.0)
                except socket.timeout:
                    self.fail("an honest client got no answer in 60 s")
                self.assertIsNotNone(frame, "the core closed an honest connection")
                self.assertEqual(frame[:2], (2, BOUND_OPCODE))
                slowest = max(slowest, time.monotonic() - started)
            time.sleep(0.02)
        return slowest

    def _peak_rss_mib(self, core) -> float:
        for line in Path(f"/proc/{core.pid}/status").read_text().splitlines():
            if line.startswith("VmHWM:"):
                return int(line.split()[1]) / 1024
        self.fail("no VmHWM in the core's status")

    def _cpu_s(self, core) -> float:
        fields = Path(f"/proc/{core.pid}/stat").read_text().rpartition(")")[2].split()
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")

    def test_trees_replaced_before_a_commit_cost_nothing(self):
        core = self._heavy_core("staged", 60)
        slowest = self._slowest_answer(core, for_s=4.0)
        cpu = self._cpu_s(core)
        print(f"60 staged trees: slowest answer {slowest:.3f} s, cpu {cpu:.2f} s", file=sys.stderr)
        self.assertLess(slowest, self.ANSWER_WITHIN_S)
        self.assertLess(cpu, self.CPU_WITHIN_S, "the core read trees nobody committed")
        self.assertNotIn("realm_died", core.kinds())

    def test_a_tree_staged_on_every_surface_is_not_held_in_memory(self):
        core = self._heavy_core("surfaces", 15)
        slowest = self._slowest_answer(core, for_s=4.0)
        peak = self._peak_rss_mib(core)
        print(
            f"trees on 15 more surfaces: peak {peak:.0f} MiB, slowest answer {slowest:.3f} s",
            file=sys.stderr,
        )
        # The payload alone is 7 MiB, and reading one takes about 100.
        self.assertLess(peak, 100, "the core read trees nobody committed")
        self.assertLess(slowest, self.ANSWER_WITHIN_S)
        self.assertNotIn("realm_died", core.kinds())

    def test_a_tree_with_every_commit_delays_only_its_own_realm(self):
        core = self._heavy_core("commits")
        slowest = self._slowest_answer(core, for_s=8.0)
        peak = self._peak_rss_mib(core)
        print(
            f"a tree with every commit: slowest answer {slowest:.3f} s, peak {peak:.0f} MiB",
            file=sys.stderr,
        )
        self.assertLess(slowest, self.ANSWER_WITHIN_S)
        self.assertNotIn("realm_died", core.kinds(), "every message was legal")
        os.kill(core.pid, signal.SIGUSR1)
        deadline = time.monotonic() + self.ANSWER_WITHIN_S
        while "dead_man_triggered" not in core.kinds():
            self.assertLess(time.monotonic(), deadline, "the dead-man switch did not fire")
            time.sleep(0.02)


if __name__ == "__main__":
    unittest.main()
