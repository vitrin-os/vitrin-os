# SPDX-License-Identifier: Apache-2.0
"""``request_rows`` over a mocked core (P2.5.7).

The SDK's half of the ask: the request bytes, the three terminals and how each
is paired with its request, the memfd the core owes, and what the payload is
held to before a row of it reaches a caller. What ``Grant.rows`` makes of the
answers is ``test_rows.py``. This is a component test; the real chain is
``tests/integration/test_real_native_rows.py``.
"""

from __future__ import annotations

import errno
import os
import struct

import flows
import pytest

from vitrin_os import (
    MalformedTree,
    NodeInvalidated,
    NodeRole,
    NotGranted,
    RowsBusy,
    RowsFailed,
    RowsTimedOut,
    ServerContractViolation,
    connect,
)
from vitrin_os.messages import RowsReadyEvent, encode_sync
from vitrin_os.protocol import Refusal, RowsFailure, Verb

LIST = 5
BASE = 0x80000001
ROLE_LIST, ROLE_LIST_ITEM, ROLE_LABEL = (
    int(role) for role in (NodeRole.LIST, NodeRole.LIST_ITEM, NodeRole.LABEL)
)
ALIVE = [("expect", encode_sync(1)), ("send", flows.done_frame(1))]


def _record(node_id: int, role: int, *, children=(), bounds=None, name=None, counts=()) -> bytes:
    """One node record, from the tables of docs/protocol/12-semantic-nodes.md."""
    props = [(1, name.encode())] if name else []
    props += [(at, struct.pack("<I", value)) for at, value in counts]
    body = struct.pack("<III", node_id, role, bounds is not None)
    body += struct.pack("<iiII", *(bounds or (0, 0, 0, 0)))
    body += struct.pack("<I", 0)
    body += struct.pack(f"<{len(children) + 1}I", len(children), *children)
    body += struct.pack("<I", len(props))
    body += b"".join(struct.pack("<II", at, len(value)) + value for at, value in props)
    return struct.pack("<I", len(body)) + body


def _rows(first: int, count: int, *, total=10_000, base=BASE, **row) -> bytes:
    """What the core sends for ``count`` rows from ``first`` on."""
    ids = range(base + 1, base + 1 + count)
    counts = [(5, total)] if total is not None else []
    records = [_record(base, ROLE_LIST, children=ids, counts=counts)]
    for place, node_id in enumerate(ids, first):
        how = {"role": ROLE_LIST_ITEM, "counts": [(4, place)], "name": f"Row {place}"} | row
        records.append(_record(node_id, **how))
    return b"VTRE" + struct.pack("<III", 1, count + 1, base) + b"".join(records)


def _asked(cookie: int = 1, first: int = 7000, count: int = 3) -> tuple:
    return (
        "expect",
        flows.request_rows_frame(cookie=cookie, node_id=LIST, first=first, count=count),
    )


def _answer(content: bytes, *, cookie: int = 1, version: int = 40, size=None) -> tuple:
    size = len(content) if size is None else size
    return (
        "send_memfd",
        flows.rows_ready_frame(cookie=cookie, size=size, version=version),
        content,
    )


def _grant(server, *steps: tuple):
    server.run([*flows.granted_steps(), *steps])
    conn = connect(
        server.path,
        identity=flows.IDENTITY,
        credential_type=flows.CREDENTIAL_TYPE,
        credential=flows.CREDENTIAL,
        timeout=5.0,
    )
    return conn, conn.request_grant().await_consent()


def test_the_rows_an_app_hands_over(server) -> None:
    conn, grant = _grant(server, _asked(), _answer(_rows(7000, 3)), *ALIVE)
    tree, version, size = grant._ask_rows(LIST, 7000, 3)
    assert version == 40 and size > 100 and tree.root.size_of_set == 10_000
    rows = tree.children(tree.root)
    assert [(row.name, row.position_in_set) for row in rows] == [
        ("Row 7000", 7000),
        ("Row 7001", 7001),
        ("Row 7002", 7002),
    ]
    assert all(node.bounds is None and node.id >= 0x80000000 for node in tree)
    assert grant._view._tree_cache.version == 0, "an answer is no tree of the view"
    conn.sync()
    conn.close()


def test_fewer_rows_and_none_are_answers(server) -> None:
    conn, grant = _grant(
        server,
        _asked(),
        _answer(_rows(7000, 1)),
        _asked(cookie=2, first=7001, count=2),
        _answer(_rows(7001, 0), cookie=2),
    )
    assert len(grant._ask_rows(LIST, 7000, 3)[0]) == 2
    tree, *_ = grant._ask_rows(LIST, 7001, 2)
    assert len(tree) == 1 and tree.root.children == ()
    conn.close()


@pytest.mark.parametrize(
    ("reason", "error"),
    [
        (RowsFailure.TIMED_OUT, RowsTimedOut),
        (RowsFailure.BUSY, RowsBusy),
        (RowsFailure.GONE, NodeInvalidated),
        (RowsFailure.INTERNAL, RowsFailed),
    ],
)
def test_an_admitted_ask_with_no_rows_is_a_typed_error(server, reason, error) -> None:
    conn, grant = _grant(
        server,
        _asked(),
        ("send", flows.rows_unavailable_frame(cookie=1, reason=int(reason))),
        *ALIVE,
    )
    with pytest.raises(error) as caught:
        grant._ask_rows(LIST, 7000, 3)
    assert caught.value.node_id == LIST
    conn.sync()
    assert not conn.closed, "the connection and the grant are as they were"
    conn.close()


def test_an_app_that_offers_no_rows_is_no_error(server) -> None:
    conn, grant = _grant(
        server,
        _asked(),
        ("send", flows.rows_unavailable_frame(cookie=1, reason=int(RowsFailure.NOT_OFFERED))),
    )
    assert grant._ask_rows(LIST, 7000, 3) is None
    conn.close()


def test_a_refused_ask_raises_and_leaves_nothing_open(server) -> None:
    refused = flows.refused_frame(verb=int(Verb.OBSERVE), code=int(Refusal.NOT_GRANTED))
    conn, grant = _grant(
        server, _asked(), ("send", refused), _asked(cookie=2), _answer(_rows(7000, 3), cookie=2)
    )
    with pytest.raises(NotGranted):
        grant._ask_rows(LIST, 7000, 3)
    assert not grant._view._rows_asked and not grant._refusals
    assert len(grant._ask_rows(LIST, 7000, 3)[0]) == 4, "the next one is answered"
    conn.close()


def test_a_wait_has_no_deadline_of_its_own(server) -> None:
    # The core bounds it; the SDK has no steady-state timeout to add to that.
    conn, grant = _grant(server, _asked(), ("sleep", 0.6), _answer(_rows(7000, 3)))
    assert grant._ask_rows(LIST, 7000, 3) is not None
    conn.close()


def test_the_answer_to_an_interrupted_ask_is_not_taken_for_the_next(server, monkeypatch) -> None:
    conn, grant = _grant(
        server,
        _asked(),
        _asked(cookie=2, first=20),
        _answer(_rows(7000, 3)),
        _answer(_rows(20, 3), cookie=2),
        _asked(cookie=3, first=30),
        _answer(_rows(30, 3), cookie=3),
    )

    def interrupted(predicate) -> None:
        raise KeyboardInterrupt

    with monkeypatch.context() as patch:
        patch.setattr(conn, "_run_until", interrupted)
        with pytest.raises(KeyboardInterrupt):
            grant._ask_rows(LIST, 7000, 3)
    tree, *_ = grant._ask_rows(LIST, 20, 3)
    assert [row.position_in_set for row in tree.children(tree.root)] == [20, 21, 22]
    (left,) = grant._view._rows_answers.values()
    assert isinstance(left, RowsReadyEvent)
    was = os.fstat(left.fd)
    grant._ask_rows(LIST, 30, 3)
    # Closed; the server's thread may have been given its number since.
    try:
        assert not os.path.samestat(os.fstat(left.fd), was)
    except OSError as error:
        assert error.errno == errno.EBADF
    conn.close()


MALFORMED = {
    "not a tree": b"garbage",
    "the empty tree": b"VTRE" + struct.pack("<III", 1, 0, 0),
    "more rows than were asked for": _rows(7000, 4),
    "rows of another place": _rows(6999, 3),
    "a row without its place": _rows(7000, 3, counts=[]),
    "what is no row": _rows(7000, 3, role=ROLE_LABEL),
    "a row with bounds": _rows(7000, 3, bounds=(0, 0, 10, 10)),
    "an id of the view's": _rows(7000, 3, base=10),
}


@pytest.mark.parametrize("case", MALFORMED)
def test_rows_that_are_not_what_was_asked_for_are_refused_whole(server, case) -> None:
    conn, grant = _grant(server, _asked(), _answer(MALFORMED[case]), *ALIVE)
    with pytest.raises(MalformedTree):
        grant._ask_rows(LIST, 7000, 3)
    conn.sync()
    assert not conn.closed
    conn.close()


BREACHES = {
    "a size that is not the memfd's": _answer(_rows(7000, 3), size=12),
    "an answer to nothing": _answer(_rows(7000, 3), cookie=7),
    "a failure of nothing": ("send", flows.rows_unavailable_frame(cookie=7, reason=2)),
    "a reason nobody defined": ("send", flows.rows_unavailable_frame(cookie=1, reason=99)),
}


@pytest.mark.parametrize("case", BREACHES)
def test_a_core_breach_closes_the_connection(server, case) -> None:
    before = len(os.listdir("/proc/self/fd"))
    conn, grant = _grant(server, _asked(), BREACHES[case], ("linger",))
    with pytest.raises(ServerContractViolation):
        grant._ask_rows(LIST, 7000, 3)
    assert conn.closed
    server.join()
    assert len(os.listdir("/proc/self/fd")) <= before, "no descriptor is left open"
