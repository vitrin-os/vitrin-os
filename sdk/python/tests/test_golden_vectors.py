# SPDX-License-Identifier: Apache-2.0
"""The shared golden-bytes corpus, asserted against the Python codec.

These frames are byte-for-byte identical to
crates/vitrin-protocol/tests/golden.rs and shim/tests/test_golden_frames.c:
every implementation must match the *written-down* bytes, never another
implementation's encoder output, so a symmetric encode/decode bug (mirrored
endianness, reordered fields, renumbered opcodes) cannot hide.
"""

from __future__ import annotations

import struct

import pytest
import vectors

from vitrin_os import ServerContractViolation, messages, protocol
from vitrin_os.messages import (
    AttentionEvent,
    DesignatedEvent,
    FrameReadyEvent,
    LaunchedEvent,
    PowerboxRefusedEvent,
    RowsReadyEvent,
    RowsUnavailableEvent,
    TreeReadyEvent,
    decode_event,
)
from vitrin_os.tree import decode_tree
from vitrin_os.wire import HEADER_SIZE, MessageDecoder, fixed_to_float, unpack_header


def test_vector_builder_matches_corpus() -> None:
    """The test-side struct-level builder reproduces the corpus bytes."""
    assert vectors.frame(1, 1, vectors.u32(42)) == vectors.GOLDEN_SYNC
    assert (
        vectors.frame(7, 0, vectors.u32(2) + vectors.string("abc"))
        == vectors.GOLDEN_GET_REALM
    )


def test_golden_sync_uint() -> None:
    assert messages.encode_sync(42) == vectors.GOLDEN_SYNC


def test_golden_get_realm_new_id_and_string_padding() -> None:
    assert (
        messages.encode_get_realm(7, realm_id=2, name="abc")
        == vectors.GOLDEN_GET_REALM
    )


def test_golden_attention_is_a_bare_header_with_no_payload() -> None:
    # `vitrin_principal.attention` carries no arguments, forever, so the whole
    # frame is the 8-byte header. Decoding it through the SDK's own event table
    # is what proves the opcode is right: opcode 0 would have been `bound` and
    # would have raised on a missing string.
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_ATTENTION)
    assert (object_id, size, opcode, fd_count) == (2, 8, 1, 0)
    event = decode_event(
        "vitrin_principal", opcode, vectors.GOLDEN_ATTENTION[HEADER_SIZE:], fd=None
    )
    assert isinstance(event, AttentionEvent)


def test_golden_pointer_move_negative_int() -> None:
    # -1 as two's-complement little-endian i32 pins signedness + endianness.
    assert messages.encode_move(3, x=-1, y=2) == vectors.GOLDEN_MOVE


def test_golden_seat_motion_fixed_point() -> None:
    # The shim class is not spoken by this SDK; the vector pins the generic
    # header layout and the signed 24.8 fixed-point interpretation.
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_SEAT_MOTION)
    assert (object_id, size, opcode, fd_count) == (9, 20, 0, 0)
    dec = MessageDecoder(vectors.GOLDEN_SEAT_MOTION[HEADER_SIZE:])
    assert fixed_to_float(dec.fixed_bits()) == 1.5
    assert fixed_to_float(dec.fixed_bits()) == -1.0
    assert dec.uint() == 0  # origin physical
    dec.finish()


def test_golden_frame_ready_fd_header_and_fourcc_enum() -> None:
    # fd_count=1 in the header, fd bytes NEVER in the body; format is the
    # 'XR24' DRM fourcc (0x34325258) little-endian.
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_FRAME_READY)
    assert (object_id, size, opcode, fd_count) == (5, 28, 0, 1)
    event = decode_event(
        "vitrin_view", opcode, vectors.GOLDEN_FRAME_READY[HEADER_SIZE:], fd=99
    )
    assert isinstance(event, FrameReadyEvent)
    assert event.fd == 99
    assert event.format == 0x34325258
    assert (event.width, event.height, event.stride) == (1, 2, 4)
    assert event.flags == 0


# ---------------------------------------------------------------------------
# The version-2 layout and launcher facets (WS-E.1.5, #211).
#
# Seven messages, and between them every shape the three facets have: two
# structural mints that differ only in their opcode, a third that differs
# again, two argument-free requests that differ only in their object id, an
# enum-carrying request, and the one reply-bearing event. Encoders are
# asserted against the written-down bytes; the event is decoded through the
# SDK's own interface-keyed table, because a vector that only round-tripped
# through the encoder would pass with a reordered opcode table.
# ---------------------------------------------------------------------------


def test_golden_get_launcher_is_request_zero_on_the_grant() -> None:
    assert (
        messages.encode_get_launcher(4, facet_id=11) == vectors.GOLDEN_GET_LAUNCHER
    )


def test_golden_get_layout_focus_is_request_one_on_the_grant() -> None:
    assert (
        messages.encode_get_layout_focus(4, facet_id=12)
        == vectors.GOLDEN_GET_LAYOUT_FOCUS
    )


def test_golden_get_layout_arrange_is_request_two_on_the_grant() -> None:
    assert (
        messages.encode_get_layout_arrange(4, facet_id=13)
        == vectors.GOLDEN_GET_LAYOUT_ARRANGE
    )


def test_the_structural_mints_differ_only_in_opcode_and_minted_id() -> None:
    """The mints are one byte apart, so their ORDER is the whole contract.

    Stated as an assertion rather than a comment: if the IDL's request order
    ever changed, each frame would stay individually well-formed and the SDK
    would silently mint the wrong facet from the right grant — the one drift
    a per-message equality check would still pass, since each encoder would
    have been "fixed" to match its own new vector.

    Four of `vitrin_grant`'s five mints; `get_egress` (request 4) is outside
    this guard because the SDK has no encoder for it to be checked against.
    """
    opcodes = [
        unpack_header(v)[2]
        for v in (
            vectors.GOLDEN_GET_LAUNCHER,
            vectors.GOLDEN_GET_LAYOUT_FOCUS,
            vectors.GOLDEN_GET_LAYOUT_ARRANGE,
            vectors.GOLDEN_GET_POWERBOX,
        )
    ]
    assert opcodes == [0, 1, 2, 3]


def test_golden_focus_and_launch_are_bare_headers_told_apart_by_object() -> None:
    """Both are argument-free, so only the object id distinguishes them.

    `launch` starts a process and `focus` moves the output; on the wire the
    two frames are identical but for four bytes. Pinning that here is what
    keeps "the object is the capability" a checked property of this codec
    rather than a sentence in a document.
    """
    assert messages.encode_launch(11) == vectors.GOLDEN_LAUNCH
    assert messages.encode_focus(12) == vectors.GOLDEN_FOCUS
    assert unpack_header(vectors.GOLDEN_LAUNCH) == (11, 8, 0, 0)
    assert unpack_header(vectors.GOLDEN_FOCUS) == (12, 8, 0, 0)
    assert vectors.GOLDEN_LAUNCH[4:] == vectors.GOLDEN_FOCUS[4:]


def test_golden_set_fullscreen_carries_the_mode_enum() -> None:
    assert (
        messages.encode_set_fullscreen(13, mode=protocol.LayoutMode.FULLSCREEN)
        == vectors.GOLDEN_SET_FULLSCREEN
    )
    # ...and windowed is the same frame with a zero, which is the whole of the
    # enum. An out-of-range value is fatal `invalid_argument` server-side, so
    # the encoder refuses it locally rather than killing the connection.
    windowed = bytearray(vectors.GOLDEN_SET_FULLSCREEN)
    windowed[8] = 0
    assert (
        messages.encode_set_fullscreen(13, mode=protocol.LayoutMode.WINDOWED)
        == bytes(windowed)
    )
    with pytest.raises(ValueError):
        messages.encode_set_fullscreen(13, mode=2)


def test_golden_launched_decodes_the_core_minted_realm_id() -> None:
    """The one reply-bearing message of the three facets.

    Decoded through `decode_event`'s interface-keyed table rather than by a
    hand-rolled read, so this fails if `launched` is not event 0 on
    `vitrin_launcher` — the same property `test_golden_attention_...` pins
    for `vitrin_principal`.
    """
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_LAUNCHED)
    assert (object_id, size, opcode, fd_count) == (11, 20, 0, 0)
    event = decode_event(
        "vitrin_launcher", opcode, vectors.GOLDEN_LAUNCHED[HEADER_SIZE:], fd=None
    )
    assert isinstance(event, LaunchedEvent)
    # The id is opaque and server-minted: this SDK must carry it through
    # unparsed. `kiosk.1` has the `<template>.<n>` shape the core mints, and
    # nothing here may depend on that shape.
    assert event.realm == "kiosk.1"


# ---------------------------------------------------------------------------
# The version-2 powerbox facet (P2.6.6, #190).
#
# Five messages: the fourth structural mint, the two asks (one carrying an
# enum, one carrying nothing at all), and the two terminals -- one of which
# declares an fd and the other of which is a second, unrelated `refused`.
# Encoders are asserted against the written-down bytes; both events are
# decoded through the SDK's own interface-keyed table, because a vector that
# only round-tripped through an encoder would pass with a reordered opcode
# table.
# ---------------------------------------------------------------------------

def test_golden_get_powerbox_is_request_three_on_the_grant() -> None:
    assert (
        messages.encode_get_powerbox(4, facet_id=14) == vectors.GOLDEN_GET_POWERBOX
    )


def test_golden_request_file_carries_the_mode_enum_and_nothing_else() -> None:
    """One enum argument, and the absence of every other one is the contract.

    `mode` selects the chrome the human sees; there is no filename, filter or
    starting directory, because each would be an agent-supplied string steering
    a window the human is meant to trust. Pinning the frame's *size* is what
    makes that absence a checked property: an argument appended here would
    change it.
    """
    assert (
        messages.encode_request_file(14, mode=protocol.DesignationMode.READ_WRITE)
        == vectors.GOLDEN_REQUEST_FILE
    )
    read = bytearray(vectors.GOLDEN_REQUEST_FILE)
    read[8] = 0
    assert (
        messages.encode_request_file(14, mode=protocol.DesignationMode.READ)
        == bytes(read)
    )
    assert unpack_header(vectors.GOLDEN_REQUEST_FILE)[1] == 12  # header + one uint
    # Out of range is fatal `invalid_argument` server-side, so the encoder
    # refuses it locally rather than costing the caller its connection.
    with pytest.raises(ValueError):
        messages.encode_request_file(14, mode=2)


def test_golden_request_dir_is_a_bare_header_at_opcode_one() -> None:
    """No arguments at all, and the opcode is what tells it from `request_file`.

    `request_dir` deliberately takes no mode: a subtree picker has one chrome,
    so a mode here would steer nothing while putting the widest ask this verb
    can make in the least visible place.
    """
    assert messages.encode_request_dir(14) == vectors.GOLDEN_REQUEST_DIR
    assert unpack_header(vectors.GOLDEN_REQUEST_DIR) == (14, 8, 1, 0)
    assert unpack_header(vectors.GOLDEN_REQUEST_FILE)[2] == 0


def test_golden_designated_decodes_through_the_fd_bearing_table() -> None:
    """The one fd-bearing event this SDK hands on rather than consumes.

    Decoded through `decode_event`'s interface-keyed table, so this fails if
    `designated` is not event 0 on `vitrin_powerbox` — and the table's
    fd-count check is what pins that the descriptor is never in the body.
    """
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_DESIGNATED)
    assert (object_id, size, opcode, fd_count) == (14, 36, 0, 1)
    event = decode_event(
        "vitrin_powerbox", opcode, vectors.GOLDEN_DESIGNATED[HEADER_SIZE:], fd=99
    )
    assert isinstance(event, DesignatedEvent)
    assert event.fd == 99
    assert event.designation_id == 7
    # Two adjacent enums, given different values in the vector so that reading
    # them in the wrong order cannot pass.
    assert event.kind == protocol.DesignationKind.FILE
    assert event.mode == protocol.DesignationMode.READ_WRITE
    # Display only: a basename, never a path, and nothing here resolves it.
    assert event.name == "notes.txt"


def test_golden_powerbox_refused_is_event_one_and_not_the_grants_refusal() -> None:
    """The facet's own refusal, which is a different voice from the grant's.

    `vitrin_grant.refused` answers whether the grant may ask at all;
    this event answers what happened after an ask was allowed. They are
    different interfaces, different opcodes and different argument lists — one
    uint here against three there — and the SDK maps them to different types
    for the same reason.
    """
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_POWERBOX_REFUSED)
    assert (object_id, size, opcode, fd_count) == (14, 12, 1, 0)
    event = decode_event(
        "vitrin_powerbox", opcode, vectors.GOLDEN_POWERBOX_REFUSED[HEADER_SIZE:], fd=None
    )
    assert isinstance(event, PowerboxRefusedEvent)
    assert event.code == protocol.PowerboxRefusal.BUSY


# ---------------------------------------------------------------------------
# The semantic tree (P2.1.2, #324). The first two tests hold the test-side
# builder to the bytes; the rest hold the SDK's codec and its independent
# payload deserializer (P2.1.7, #329) to them.
# ---------------------------------------------------------------------------


def test_golden_tree_messages_match_the_idl_restatement() -> None:
    assert (
        vectors.frame(5, 1, vectors.u32(7) + vectors.u32(0))
        == vectors.GOLDEN_OBSERVE_TREE
    )
    assert (
        vectors.frame(5, 1, vectors.u32(70) + vectors.u32(3) + vectors.u32(0), fd_count=1)
        == vectors.GOLDEN_TREE_READY
    )
    assert (
        vectors.frame(9, 3, vectors.u32(70) + vectors.u32(1) + vectors.u32(1), fd_count=1)
        == vectors.GOLDEN_PUSH_TREE
    )
    for frame, opcode, fd_count in (
        (vectors.GOLDEN_OBSERVE_TREE, 1, 0),
        (vectors.GOLDEN_TREE_READY, 1, 1),
        (vectors.GOLDEN_PUSH_TREE, 3, 1),
    ):
        _, size, got_opcode, got_fds = unpack_header(frame)
        assert (size, got_opcode, got_fds) == (len(frame), opcode, fd_count)


def test_golden_tree_payloads_match_the_page() -> None:
    assert vectors.GOLDEN_TREE_PAYLOAD_EMPTY == b"VTRE" + struct.pack("<III", 1, 0, 0)
    record = (
        struct.pack("<III", 1, 18, 1)
        + struct.pack("<iiII", 10, 20, 80, 30)
        + struct.pack("<II", 0, 0)
        + struct.pack("<III", 1, 1, 2)
        + b"OK"
    )
    button = b"VTRE" + struct.pack("<IIII", 1, 1, 1, len(record)) + record
    assert vectors.GOLDEN_TREE_PAYLOAD_BUTTON == button
    assert len(button) == 70 and len(record) == 50


def test_golden_observe_tree_is_the_sdk_encoding() -> None:
    assert (
        messages.encode_observe_tree(5, since_version=7, options=0)
        == vectors.GOLDEN_OBSERVE_TREE
    )


def test_observe_tree_refuses_an_undefined_option_bit_before_the_wire() -> None:
    # A set unknown bit is fatal invalid_argument server-side; the encoder
    # refuses it rather than costing the caller its connection.
    with pytest.raises(ValueError, match="observe_options"):
        messages.encode_observe_tree(5, since_version=0, options=2)
    accepted = messages.encode_observe_tree(5, since_version=0, options=1)
    assert accepted[HEADER_SIZE:] == vectors.u32(0) + vectors.u32(1)


def test_golden_tree_ready_decodes_through_the_sdk_table() -> None:
    object_id, size, opcode, fd_count = unpack_header(vectors.GOLDEN_TREE_READY)
    assert (object_id, size, opcode, fd_count) == (5, len(vectors.GOLDEN_TREE_READY), 1, 1)
    event = decode_event("vitrin_view", opcode, vectors.GOLDEN_TREE_READY[HEADER_SIZE:], fd=99)
    assert event == TreeReadyEvent(fd=99, size=70, version=3, flags=0)
    # fd_count 1 is part of the signature: the same body without a
    # descriptor is a contract violation, not a tree.
    with pytest.raises(ServerContractViolation, match="fd count"):
        decode_event("vitrin_view", opcode, vectors.GOLDEN_TREE_READY[HEADER_SIZE:], fd=None)


def test_golden_rows_messages_match_the_sdk_codec() -> None:
    encoded = messages.encode_request_rows(5, cookie=9, node_id=5, first=7000, count=200)
    assert encoded == vectors.GOLDEN_REQUEST_ROWS

    ready = vectors.GOLDEN_ROWS_READY
    assert unpack_header(ready) == (5, len(ready), 2, 1)
    event = decode_event("vitrin_view", 2, ready[HEADER_SIZE:], fd=99)
    assert event == RowsReadyEvent(cookie=9, fd=99, size=70, version=3)
    with pytest.raises(ServerContractViolation, match="fd count"):
        decode_event("vitrin_view", 2, ready[HEADER_SIZE:], fd=None)

    unavailable = vectors.GOLDEN_ROWS_UNAVAILABLE
    assert unpack_header(unavailable) == (5, len(unavailable), 3, 0)
    event = decode_event("vitrin_view", 3, unavailable[HEADER_SIZE:], fd=None)
    assert event == RowsUnavailableEvent(cookie=9, reason=protocol.RowsFailure.TIMED_OUT)


@pytest.mark.parametrize(
    "wrong",
    [
        {"node_id": 0},
        {"count": 0},
        {"count": 4097},
        {"first": -1},
        {"first": 0xFFFFFFFF, "count": 1},
    ],
)
def test_request_rows_refuses_what_is_fatal_before_the_wire(wrong) -> None:
    asked = {"cookie": 1, "node_id": 5, "first": 0, "count": 1}
    messages.encode_request_rows(5, **asked)
    messages.encode_request_rows(5, **asked | {"first": 0xFFFFFFFE})
    with pytest.raises(ValueError):
        messages.encode_request_rows(5, **asked | wrong)


def test_golden_payloads_decode_through_the_independent_deserializer() -> None:
    empty = decode_tree(vectors.GOLDEN_TREE_PAYLOAD_EMPTY)
    assert len(empty) == 0 and empty.root is None
    button = decode_tree(vectors.GOLDEN_TREE_PAYLOAD_BUTTON)
    node = button.root
    assert node is not None and len(button) == 1
    assert node.id == 1
    assert node.role == protocol.NodeRole.BUTTON == 18
    assert node.states == frozenset()
    assert (node.bounds.x, node.bounds.y, node.bounds.width, node.bounds.height) == (10, 20, 80, 30)
    assert node.children == ()
    assert node.name == "OK"
    assert node.description is None and node.value is None and node.confidence is None


def test_golden_delta_payloads_apply_through_the_independent_reader() -> None:
    # The page's two worked deltas (P2.2.5), against the one-button tree held
    # at version 3, read by the SDK's own delta reader.
    from vitrin_os import TreeCache

    cache = TreeCache()
    cache.take_full(vectors.GOLDEN_TREE_PAYLOAD_BUTTON, 3, accept_synthetic=False)
    assert len(vectors.GOLDEN_DELTA_PAYLOAD_UNCHANGED) == 24
    tree = cache.take_delta(vectors.GOLDEN_DELTA_PAYLOAD_UNCHANGED, 5, accept_synthetic=False)
    assert cache.version == 5 and tree.root is not None and tree.root.name == "OK"
    assert cache.canonical() == vectors.GOLDEN_TREE_PAYLOAD_BUTTON

    cache = TreeCache()
    cache.take_full(vectors.GOLDEN_TREE_PAYLOAD_BUTTON, 3, accept_synthetic=False)
    assert len(vectors.GOLDEN_DELTA_PAYLOAD_RENAMED) == 60
    tree = cache.take_delta(vectors.GOLDEN_DELTA_PAYLOAD_RENAMED, 4, accept_synthetic=False)
    renamed = vectors.GOLDEN_TREE_PAYLOAD_BUTTON[:-2 - 12] + struct.pack("<III", 1, 1, 4) + b"Done"
    renamed = renamed[:16] + struct.pack("<I", 52) + renamed[20:]
    assert cache.canonical() == renamed
    assert tree.root is not None and tree.root.name == "Done"
    assert tree.root.bounds is not None and tree.root.bounds.center == (50, 35)
