# SPDX-License-Identifier: Apache-2.0
"""Node-addressed acts under compare-and-swap: ``Grant.actuate`` (P2.3.6).

PRD Doc 2 §18 step 5, against the mock core: ``click(node.id)`` and
``type_into(...)`` go on the wire as ``click_node`` and ``type_into`` with the
observed epoch, one sync barrier bounds the answer, and a ``stale`` answer is
raised as :class:`StaleEpoch` carrying both epochs. The bytes the SDK must
send are built here from the IDL's argument order (``vectors.frame``), not by
the SDK's own encoders, so an encoder that drifted from the IDL fails here.

What the mock cannot say is whether a real core answers that way; the real
chain is ``tests/integration/test_real_in_transition.py`` (P2.3.4) and the
``prd_18_steps_4_5.py`` reference client (P2.3.6).
"""

from __future__ import annotations

import pytest

import flows
from vectors import frame, string, u32
from vitrin_os import (
    GrantRefused,
    Revoked,
    StaleEpoch,
    Verb,
    click,
    connect,
    type_into,
)
from vitrin_os.messages import encode_sync

# vitrin_actuator_pointer.click_node is request opcode 3, after move, button,
# scroll; vitrin_actuator_text.type_into is request opcode 1, after type;
# vitrin_grant.stale is event opcode 2, after resolved and refused.
OP_CLICK_NODE = 3
OP_TYPE_INTO = 1
EV_STALE = 2


def click_node_bytes(node_id: int, expected_epoch: int) -> bytes:
    return frame(flows.POINTER_ID, OP_CLICK_NODE, u32(node_id) + u32(expected_epoch))


def type_into_bytes(node_id: int, text: str, expected_epoch: int) -> bytes:
    return frame(flows.TEXT_ID, OP_TYPE_INTO, u32(node_id) + string(text) + u32(expected_epoch))


def stale_bytes(verb: int, node_id: int, current_epoch: int, retry_after_epoch: int) -> bytes:
    return frame(
        flows.GRANT_ID,
        EV_STALE,
        u32(verb) + u32(node_id) + u32(current_epoch) + u32(retry_after_epoch),
    )


def _connect(server):
    return connect(
        server.path,
        identity=flows.IDENTITY,
        credential_type=flows.CREDENTIAL_TYPE,
        credential=flows.CREDENTIAL,
        timeout=5.0,
    )


def test_a_performed_click_returns_after_one_barrier(server) -> None:
    server.run(
        [
            *flows.granted_steps(),
            ("expect", click_node_bytes(17, 41)),
            ("expect", encode_sync(1)),
            ("send", flows.done_frame(1)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    assert grant.actuate(click(17), expected_epoch=41) is None
    conn.close()


def test_a_stale_click_raises_stale_epoch_with_both_epochs(server) -> None:
    server.run(
        [
            *flows.granted_steps(),
            ("expect", click_node_bytes(17, 41)),
            ("expect", encode_sync(1)),
            ("send", stale_bytes(int(Verb.ACTUATE_POINTER), 17, 43, 0)),
            ("send", flows.done_frame(1)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(StaleEpoch) as excinfo:
        grant.actuate(click(17), expected_epoch=41)
    exc = excinfo.value
    assert (exc.node_id, exc.expected_epoch, exc.current_epoch) == (17, 41, 43)
    assert exc.retry_after_epoch == 0 and not exc.in_transition
    assert exc.verb == Verb.ACTUATE_POINTER and exc.grant_id == flows.GRANT_ID
    assert not isinstance(exc, GrantRefused), "stale is not a refusal"
    assert exc.retryable is False and "Observe again" in exc.guidance
    assert not conn.closed, "recoverable: the connection lives"
    conn.close()


def test_a_node_in_transition_carries_the_epoch_to_retry_at(server) -> None:
    server.run(
        [
            *flows.granted_steps(),
            ("expect", click_node_bytes(9, 50)),
            ("expect", encode_sync(1)),
            ("send", stale_bytes(int(Verb.ACTUATE_POINTER), 9, 50, 58)),
            ("send", flows.done_frame(1)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(StaleEpoch) as excinfo:
        grant.actuate(click(9), expected_epoch=50)
    assert excinfo.value.in_transition
    assert (excinfo.value.current_epoch, excinfo.value.retry_after_epoch) == (50, 58)
    conn.close()


def test_type_into_is_the_text_facets_sibling_and_its_stale_names_actuate_text(server) -> None:
    server.run(
        [
            *flows.granted_steps(),
            ("expect", type_into_bytes(5, "héllo", 12)),
            ("expect", encode_sync(1)),
            ("send", flows.done_frame(1)),
            ("expect", type_into_bytes(5, "again", 12)),
            ("expect", encode_sync(2)),
            ("send", stale_bytes(int(Verb.ACTUATE_TEXT), 5, 13, 0)),
            ("send", flows.done_frame(2)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    grant.actuate(type_into(5, "héllo"), expected_epoch=12)
    with pytest.raises(StaleEpoch) as excinfo:
        grant.actuate(type_into(5, "again"), expected_epoch=12)
    assert excinfo.value.verb == Verb.ACTUATE_TEXT
    conn.close()


def test_a_refusal_is_raised_as_the_refusal_and_never_as_stale(server) -> None:
    # Authority first: a revoked grant is refused, and the core never says
    # whether the node changed.
    server.run(
        [
            *flows.granted_steps(),
            ("expect", click_node_bytes(17, 41)),
            ("expect", encode_sync(1)),
            ("send", flows.refused_frame(verb=int(Verb.ACTUATE_POINTER), code=2)),
            ("send", flows.done_frame(1)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(Revoked):
        grant.actuate(click(17), expected_epoch=41)
    conn.close()


def test_the_sdk_does_not_retry_a_stale_act(server) -> None:
    # After the stale answer the next bytes on the wire are the caller's own
    # sync: had the SDK retried, they would be a second click_node.
    server.run(
        [
            *flows.granted_steps(),
            ("expect", click_node_bytes(17, 41)),
            ("expect", encode_sync(1)),
            ("send", stale_bytes(int(Verb.ACTUATE_POINTER), 17, 43, 0)),
            ("send", flows.done_frame(1)),
            ("expect", encode_sync(2)),
            ("send", flows.done_frame(2)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(StaleEpoch):
        grant.actuate(click(17), expected_epoch=41)
    conn.sync()
    conn.close()


@pytest.mark.parametrize(
    ("action", "epoch"),
    [(click(0), 1), (click(1), -1), (click(1), 1 << 32), (type_into(0, "x"), 1)],
)
def test_an_act_the_core_would_kill_the_connection_for_never_reaches_the_wire(
    server, action, epoch
) -> None:
    server.run([*flows.granted_steps(), ("expect", encode_sync(1)), ("send", flows.done_frame(1))])
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(ValueError):
        grant.actuate(action, expected_epoch=epoch)
    conn.sync()  # the next bytes are this sync: nothing was sent
    conn.close()


def test_actuate_takes_only_a_node_act(server) -> None:
    server.run([*flows.granted_steps(), ("expect", encode_sync(1)), ("send", flows.done_frame(1))])
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(TypeError):
        grant.actuate((10, 20), expected_epoch=1)  # type: ignore[arg-type]
    conn.sync()
    conn.close()


def test_a_frame_built_by_hand_has_no_tree_to_observe() -> None:
    from vitrin_os import Format, Frame

    frame_ = Frame(b"\x00" * 4, format=Format.XRGB8888, width=1, height=1, stride=4)
    with pytest.raises(ValueError):
        frame_.tree
    with pytest.raises(ValueError):
        frame_.epoch


def test_a_tree_observations_epoch_is_its_version() -> None:
    from vitrin_os import Tree, TreeObservation

    empty = Tree(nodes={}, order=(), parents={}, root=None, accept_synthetic=False)
    obs = TreeObservation(empty, 41)
    assert obs.epoch == obs.version == 41
