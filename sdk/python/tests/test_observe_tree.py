# SPDX-License-Identifier: Apache-2.0
"""`Grant.observe_tree` over a mocked core (P2.1.7).

The mocked core answers with real memfds over a real Unix socket, so what is
tested here is the SDK's half of `observe_tree` / `tree_ready`: the request
bytes, the pairing with `refused(observe, ...)`, the memfd contract the core
owes, and the split between a core that breaks its contract (the connection
closes) and a payload that is malformed (the connection lives, because the
core serves the shim's bytes unparsed). This is a component test; it is not
evidence about any real core.
"""

from __future__ import annotations

import fcntl
import os
import struct

import flows
import pytest
import vectors

from vitrin_os import (
    MalformedTree,
    NodeRole,
    RateLimited,
    ServerContractViolation,
    TreeObservation,
    connect,
)
from vitrin_os.messages import encode_sync
from vitrin_os.protocol import Refusal, Verb

BUTTON = vectors.GOLDEN_TREE_PAYLOAD_BUTTON
EMPTY = vectors.GOLDEN_TREE_PAYLOAD_EMPTY


def _connect(server):
    return connect(
        server.path,
        identity=flows.IDENTITY,
        credential_type=flows.CREDENTIAL_TYPE,
        credential=flows.CREDENTIAL,
        timeout=5.0,
    )


def _memfd(content: bytes, seals: int) -> int:
    fd = os.memfd_create("vitrin-mock-tree", os.MFD_CLOEXEC | os.MFD_ALLOW_SEALING)
    os.write(fd, content)
    if seals:
        fcntl.fcntl(fd, fcntl.F_ADD_SEALS, seals)
    return fd


THREE_SEALS = fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW | fcntl.F_SEAL_WRITE


def _tree_steps(
    content: bytes,
    *,
    version: int = 1,
    flags: int = 0,
    size: int | None = None,
    options: int = 0,
    seals: int | None = None,
) -> list[tuple]:
    reply = flows.tree_ready_frame(
        size=len(content) if size is None else size, version=version, flags=flags
    )
    if seals is None:
        answer = ("send_memfd", reply, content)  # all four seals, as a frame
    else:
        answer = ("send_fd", reply, _memfd(content, seals))
    return [("expect", flows.observe_tree_frame(options=options)), answer]


def test_observe_tree_finds_the_node(server) -> None:
    """M2.1's last step, against a mocked core: the tree arrives, the SDK
    decodes it independently, and ``find(role, name)`` returns the node."""
    server.run([*flows.granted_steps(), *_tree_steps(BUTTON, version=3)])
    conn = _connect(server)
    obs = conn.request_grant().await_consent().observe_tree()
    assert isinstance(obs, TreeObservation)
    assert obs.version == 3
    node = obs.tree.find(role="button", name="OK")
    assert node is not None and node.role == NodeRole.BUTTON
    assert node.bounds.center == (50, 35)
    assert obs.tree.accept_synthetic is False
    conn.close()


def test_three_seals_are_enough(server) -> None:
    # The IDL names shrink, grow and write; F_SEAL_SEAL adds no immutability.
    server.run([*flows.granted_steps(), *_tree_steps(BUTTON, seals=THREE_SEALS)])
    conn = _connect(server)
    assert conn.request_grant().await_consent().observe_tree().tree.find("button") is not None
    conn.close()


def test_no_tree_stored_is_the_empty_tree_at_version_0(server) -> None:
    server.run([*flows.granted_steps(), *_tree_steps(EMPTY, version=0)])
    conn = _connect(server)
    obs = conn.request_grant().await_consent().observe_tree()
    assert obs.version == 0 and len(obs.tree) == 0 and obs.tree.root is None
    # find on the empty tree is no match, not an error.
    assert obs.tree.find("button", "OK") is None
    conn.close()


def test_accept_synthetic_is_off_by_default_and_sets_the_option_bit(server) -> None:
    server.run([*flows.granted_steps(), *_tree_steps(BUTTON, options=1)])
    conn = _connect(server)
    obs = conn.request_grant().await_consent().observe_tree(accept_synthetic=True)
    assert obs.tree.accept_synthetic is True
    conn.close()


def test_a_refused_observe_raises_and_the_connection_lives(server) -> None:
    server.run(
        [
            *flows.granted_steps(),
            ("expect", flows.observe_tree_frame()),
            (
                "send",
                flows.refused_frame(
                    verb=int(Verb.OBSERVE), code=int(Refusal.RATE_LIMITED), retry_after_ms=250
                ),
            ),
            ("expect", encode_sync(1)),
            ("send", flows.done_frame(1)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(RateLimited) as caught:
        grant.observe_tree()
    assert caught.value.retry_after_ms == 250
    conn.sync()
    assert not conn.closed
    conn.close()


def test_a_malformed_payload_raises_and_the_connection_lives(server) -> None:
    # The core serves the shim's bytes without parsing them (E2.1), so a
    # malformed payload is not the core's breach: closing the agent's
    # connection over it would let any app cut its observers off.
    garbage = b"VTRE" + bytes([1, 0, 0, 0, 1, 0, 0, 0, 9, 0, 0, 0])  # root 9, no record
    server.run(
        [
            *flows.granted_steps(),
            *_tree_steps(garbage),
            ("expect", encode_sync(1)),
            ("send", flows.done_frame(1)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(MalformedTree):
        grant.observe_tree()
    assert not conn.closed
    conn.sync()
    conn.close()


def test_a_synthetic_node_unasked_is_malformed_not_fatal(server) -> None:
    record = struct.pack("<IIIiiIIIIII", 1, 18, 0, 0, 0, 0, 0, 1, 0x8001, 0, 0)
    payload = b"VTRE" + struct.pack("<IIII", 1, 1, 1, len(record)) + record
    server.run([*flows.granted_steps(), *_tree_steps(payload), ("linger",)])
    conn = _connect(server)
    with pytest.raises(MalformedTree, match="did not accept synthetic"):
        conn.request_grant().await_consent().observe_tree()
    assert not conn.closed
    conn.close()


CORE_BREACHES = {
    "unsealed memfd": ({"seals": 0}, "seals"),
    "write seal missing": ({"seals": fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW}, "seals"),
    "size disagrees with the memfd": ({"size": len(BUTTON) - 1}, "size"),
    "delta flag": ({"flags": 1}, "delta"),
    "synthetic flag unasked": ({"flags": 2}, "synthetic"),
    "undefined flag": ({"flags": 4}, "undefined flags"),
    "version 0 with a tree": ({"version": 0}, "version 0"),
}


@pytest.mark.parametrize("case", sorted(CORE_BREACHES))
def test_a_core_breach_closes_the_connection(server, case: str) -> None:
    overrides, needle = CORE_BREACHES[case]
    server.run([*flows.granted_steps(), *_tree_steps(BUTTON, **overrides), ("linger",)])
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(ServerContractViolation, match=needle):
        grant.observe_tree()
    assert conn.closed
    # The received descriptor was closed on the failure path too.
    server.join()
    assert _mock_memfds() == []


def _mock_memfds() -> list[str]:
    """Descriptors in this process that are the mocked core's memfds."""
    found = []
    for name in os.listdir("/proc/self/fd"):
        try:
            target = os.readlink(f"/proc/self/fd/{name}")
        except OSError:
            continue  # the listing's own descriptor, gone by now
        if target.startswith("/memfd:vitrin-mock-"):
            found.append(target)
    return found


def test_the_tree_fd_is_closed_after_a_good_observe(server) -> None:
    # The mocked core runs in this process, so a raw descriptor count also
    # counts its sockets; what is asserted is that no tree memfd survives,
    # once the core's thread has finished and closed its own copies.
    server.run([*flows.granted_steps(), *_tree_steps(BUTTON), *_tree_steps(BUTTON, version=2)])
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    grant.observe_tree()
    assert grant.observe_tree().version == 2
    conn.close()
    server.join()
    assert _mock_memfds() == []
