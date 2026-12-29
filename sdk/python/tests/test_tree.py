# SPDX-License-Identifier: Apache-2.0
"""`vitrin_os.tree`: the independent `canonical_v1` deserializer and `find`.

Three groups:

1. **Lookups against the P2.1.5 fixtures** (`tests/golden/a11y/*.vtree`): the
   trees the shim's own normalizer makes from AT-SPI dumps recorded from real
   Firefox ESR and a real GTK 4 app. They were written by the C serializer
   and are read here by a decoder written separately from the same page, so
   a lookup that works on them is also evidence the two implementations
   agree (D8). Role-only, name-only, role+name, nth-match, no-match and
   unknown-role lookups are each covered on both.
2. **Well-formedness**: one payload per rule of the page's "What makes a
   payload well-formed" and per bound, each rejected whole. Payloads are
   built here with ``struct.pack`` from the page's tables, not with anything
   the SDK exports.
3. **Rows that are not in the tree**: what a tree says of a list whose rows
   it holds some of, and what a lookup that finds nothing says about it.
4. **`accept_synthetic`**, defaulted off.
"""

from __future__ import annotations

import struct
import warnings
from pathlib import Path

import pytest

from vitrin_os import (
    AmbiguousMatch,
    Completeness,
    MalformedTree,
    NodeRole,
    NodeState,
    PartialSearch,
    decode_tree,
)

FIXTURES = Path(__file__).resolve().parents[3] / "tests" / "golden" / "a11y"

# ---------------------------------------------------------------------------
# 1. Lookups against the P2.1.5 fixtures
# ---------------------------------------------------------------------------

# The fixtures live in the repository tree, outside the SDK, so they are
# absent from an installed sdist for exactly the reason the IDL is: the same
# machine state, held by `conftest.py` to the same require-variable.
needs_fixtures = [
    pytest.mark.capability("idl"),
    pytest.mark.skipif(
        not FIXTURES.is_dir(), reason=f"fixtures not present at {FIXTURES} (not a repo checkout)"
    ),
]


def _fixture(name: str):
    return decode_tree((FIXTURES / f"{name}.vtree").read_bytes())


@pytest.fixture(params=["firefox-esr", "gtk4"])
def app_tree(request):
    return request.param, _fixture(request.param)


def _fixture_test(fn):
    for mark in needs_fixtures:
        fn = mark(fn)
    return fn


@_fixture_test
def test_fixtures_decode_into_one_tree_in_document_order(app_tree) -> None:
    name, tree = app_tree
    assert len(tree) > 50, f"{name}: a fixture of a real form should not be tiny"
    assert tree.root is not None and tree.root.role == NodeRole.APPLICATION
    # Document order is pre-order from the root. The shim numbers nodes in
    # that order, so here it is also ascending id: two independent
    # statements of one order agreeing.
    ids = [node.id for node in tree]
    assert ids == sorted(ids) == list(range(1, len(tree) + 1))
    for node in tree:
        for child in tree.children(node):
            assert tree.parent(child) is node
    assert tree.parent(tree.root) is None


@_fixture_test
def test_role_only_lookup(app_tree) -> None:
    _, tree = app_tree
    node = tree.find("password_input")
    assert node is not None and node.role == NodeRole.PASSWORD_INPUT
    # The enum spelling and the page's spelling are the same lookup.
    assert tree.find(NodeRole.PASSWORD_INPUT) is node
    # Roles are matched exactly: a password field is not a text input.
    assert node not in tree.find_all("text_input")
    multiline = tree.find("multiline_text_input")
    assert multiline is not None and multiline.value == "a\nb"


@_fixture_test
def test_name_only_lookup() -> None:
    firefox = _fixture("firefox-esr")
    node = firefox.find(name="Search or enter address")
    assert node is not None and node.role == NodeRole.TEXT_INPUT
    gtk = _fixture("gtk4")
    node = gtk.find(name="Password")
    # GTK names the label, not the field: the lookup finds what is there.
    assert node is not None and node.role == NodeRole.LABEL
    # Names match exactly: case and a prefix are both misses.
    assert firefox.find(name="search or enter address") is None
    assert gtk.find(name="Passw") is None


@_fixture_test
def test_name_only_lookup_that_hits_two_roles_is_ambiguous(app_tree) -> None:
    _, tree = app_tree
    # A check box and the label beside it share the name in both toolkits.
    with pytest.raises(AmbiguousMatch) as caught:
        tree.find(name="Remember me")
    roles = {m.role for m in caught.value.matches}
    assert NodeRole.CHECK_BOX in roles and NodeRole.LABEL in roles
    assert isinstance(caught.value, LookupError)


@_fixture_test
def test_role_and_name_lookup(app_tree) -> None:
    _, tree = app_tree
    box = tree.find("check_box", "Remember me")
    assert box is not None and box.role == NodeRole.CHECK_BOX
    # Implied states are the producer's: checked arrives with checkable.
    assert {NodeState.CHECKED, NodeState.CHECKABLE} <= box.states
    mixed = tree.find("check_box", "Some")
    assert mixed is not None and NodeState.MIXED in mixed.states
    send = tree.find("button", "Send")
    assert send is not None and NodeState.DISABLED in send.states


@_fixture_test
def test_nth_match_lookup_in_document_order() -> None:
    tree = _fixture("firefox-esr")
    closes = tree.find_all("button", "Close")
    assert len(closes) == 3
    assert [n.id for n in closes] == sorted(n.id for n in closes)
    with pytest.raises(AmbiguousMatch) as caught:
        tree.find("button", "Close")
    assert caught.value.matches == tuple(closes)
    assert [tree.find("button", "Close", nth=i) for i in range(3)] == closes
    # Past the last match is a lookup that finds nothing: a return value.
    assert tree.find("button", "Close", nth=3) is None
    # nth on a single match is allowed and means the same node.
    assert tree.find("button", "Send", nth=0) is tree.find("button", "Send")
    with pytest.raises(ValueError, match="nth"):
        tree.find("button", "Close", nth=-1)

    gtk = _fixture("gtk4")
    boxes = gtk.find_all("check_box")
    assert [b.name for b in boxes] == ["Remember me", "Some", "Free", "Paid"]
    assert gtk.find("check_box", nth=2).name == "Free"


@_fixture_test
def test_no_match_is_a_return_value_not_an_exception(app_tree) -> None:
    _, tree = app_tree
    assert tree.find("button", "No such button") is None
    assert tree.find_all("button", "No such button") == []
    assert tree.find(name="No such name") is None
    # A role the vocabulary has and the tree does not is also just no match.
    assert tree.find("terminal") is None
    assert tree.find_all(NodeRole.TERMINAL) == []


@_fixture_test
def test_unknown_role_lookup_raises_rather_than_finding_nothing(app_tree) -> None:
    _, tree = app_tree
    # A misspelt role must not read as "the element is not there yet".
    with pytest.raises(ValueError, match="not a node_role"):
        tree.find("buton")
    with pytest.raises(ValueError, match="not a node_role"):
        tree.find_all("Button", "Send")
    # AccessKit's CamelCase is not the page's spelling.
    with pytest.raises(ValueError, match="not a node_role"):
        tree.find("PasswordInput")
    # A bare int is refused: AccessKit's and AT-SPI's numbers are not ours.
    with pytest.raises(TypeError, match="role must be"):
        tree.find(18)
    with pytest.raises(TypeError, match="needs a role, a name, or both"):
        tree.find()


def test_unknown_role_in_a_payload_rejects_the_payload() -> None:
    # The other side of "unknown role": a record whose role value is not a
    # node_role. The page lets a reader skip unknown properties only.
    with pytest.raises(MalformedTree, match="not a node_role"):
        decode_tree(_payload([_record(1, role=182)], root=1))


# ---------------------------------------------------------------------------
# 2. Well-formedness. A test-side builder, from the page's tables.
# ---------------------------------------------------------------------------


def _prop(pid: int, value: bytes) -> bytes:
    return struct.pack("<II", pid, len(value)) + value


def _record(
    node_id: int,
    *,
    role: int = 18,
    flags: int = 0,
    bounds: tuple[int, int, int, int] = (0, 0, 0, 0),
    states: list[int] = (),
    children: list[int] = (),
    props: list[bytes] = (),
    extra: bytes = b"",
    record_len: int | None = None,
) -> bytes:
    body = (
        struct.pack("<III", node_id, role, flags)
        + struct.pack("<iiII", *bounds)
        + struct.pack("<I", len(states))
        + b"".join(struct.pack("<I", s) for s in states)
        + struct.pack("<I", len(children))
        + b"".join(struct.pack("<I", c) for c in children)
        + struct.pack("<I", len(props))
        + b"".join(props)
        + extra
    )
    return struct.pack("<I", len(body) if record_len is None else record_len) + body


def _payload(
    records: list[bytes],
    *,
    root: int,
    count: int | None = None,
    magic: bytes = b"VTRE",
    fmt: int = 1,
) -> bytes:
    n = len(records) if count is None else count
    return magic + struct.pack("<III", fmt, n, root) + b"".join(records)


def _tree3(**overrides) -> bytes:
    """root 1 with children 2, 3 — the smallest tree with structure."""
    return _payload([_record(1, children=[2, 3]), _record(2), _record(3)], root=1, **overrides)


def test_the_builder_reproduces_the_pages_worked_example() -> None:
    import vectors

    button = _payload(
        [_record(1, flags=1, bounds=(10, 20, 80, 30), props=[_prop(1, b"OK")])], root=1
    )
    assert button == vectors.GOLDEN_TREE_PAYLOAD_BUTTON
    assert decode_tree(_tree3()).find(NodeRole.BUTTON, nth=2).id == 3


def test_a_text_over_4096_bytes_reads_back_from_its_runs() -> None:
    """The page's two-run example, decoded and built (P2.2.9)."""
    import vectors

    def run(node_id: int, text: bytes) -> bytes:
        key = b":1.2\0/n\0%d" % (node_id - 1)
        return _record(node_id, role=1, props=[_prop(3, text), _prop(0x8001, key)])

    text = b"a" * 4095 + b"\nb"
    field = _record(1, role=31, children=[2, 3], props=[_prop(0x8001, b":1.2\0/n")])
    payload = vectors.GOLDEN_TREE_PAYLOAD_TWO_RUNS
    assert _payload([field, run(2, text[:4096]), run(3, text[4096:])], root=1) == payload

    tree = decode_tree(payload)
    node = tree.find(NodeRole.MULTILINE_TEXT_INPUT)
    assert node.value is None
    runs = tree.children(node)
    assert {(r.role, r.bounds, r.name) for r in runs} == {(NodeRole.TEXT_RUN, None, None)}
    assert "".join(r.value for r in runs).encode() == text


MALFORMED = {
    # rule 1: magic, format, and a length the header accounts for exactly
    "short header": (b"VTRE\x01\x00\x00\x00", "shorter than the 16-byte header"),
    "bad magic": (_tree3(magic=b"VTRF"), "magic"),
    "bad format": (_tree3(fmt=2), "format"),
    "trailing bytes": (_tree3() + b"\x00", "follow the last record"),
    "missing record": (_tree3(count=4), "missing"),
    "record_len past the end": (
        _payload([_record(1, record_len=1000)], root=1),
        "runs past the payload",
    ),
    # rule 2: ids nonzero and ascending, record_len exact
    "id zero": (_payload([_record(0)], root=0, count=1), "root is 0"),
    "id zero, nonzero root": (_payload([_record(0)], root=1), "id 0"),
    "duplicate id": (
        _payload([_record(1, children=[1]), _record(1)], root=1),
        "strictly ascending",
    ),
    "descending id": (
        _payload([_record(2, children=[1]), _record(1)], root=2),
        "strictly ascending",
    ),
    "record_len too long": (_payload([_record(1, extra=b"\x00\x00")], root=1), "leaves 2 bytes"),
    "record_len too short": (
        _payload([_record(1, props=[_prop(1, b"OK")], record_len=40 + 6)], root=1),
        "past the end of its record",
    ),
    # rule 3: root
    "root zero with nodes": (_payload([_record(1)], root=0), "root is 0"),
    "root with no nodes": (_payload([], root=1), "root is 1"),
    "root not a record": (_payload([_record(1)], root=7), "root 7"),
    "root in a child list": (
        _payload([_record(1, children=[2]), _record(2, children=[1])], root=1),
        "appears in node 2's child list",
    ),
    # rule 4: one tree, no cycle, all reachable
    "child not a record": (_payload([_record(1, children=[9])], root=1), "child 9"),
    "child in two lists": (
        _payload([_record(1, children=[2, 3]), _record(2, children=[3]), _record(3)], root=1),
        "more than one child list",
    ),
    "child twice in one list": (
        _payload([_record(1, children=[2, 2]), _record(2)], root=1),
        "more than one child list",
    ),
    "unreachable node": (_payload([_record(1), _record(2)], root=1), "not reachable"),
    "detached cycle": (
        _payload([_record(1), _record(2, children=[3]), _record(3, children=[2])], root=1),
        "not reachable",
    ),
    # rule 5: states and properties ascending, enum entries, UTF-8 in bounds
    "states not ascending": (_payload([_record(1, states=[10, 9])], root=1), "states are not"),
    "state repeated": (_payload([_record(1, states=[9, 9])], root=1), "states are not"),
    "unknown state": (_payload([_record(1, states=[19])], root=1), "not a node_state"),
    "properties not ascending": (
        _payload([_record(1, props=[_prop(2, b"d"), _prop(1, b"n")])], root=1),
        "property ids are not",
    ),
    "property repeated": (
        _payload([_record(1, props=[_prop(1, b"a"), _prop(1, b"b")])], root=1),
        "property ids are not",
    ),
    "name not UTF-8": (_payload([_record(1, props=[_prop(1, b"\xff")])], root=1), "UTF-8"),
    "name is a surrogate": (
        _payload([_record(1, props=[_prop(1, b"\xed\xa0\x80")])], root=1),
        "UTF-8",
    ),
    "value with NUL": (_payload([_record(1, props=[_prop(3, b"a\x00b")])], root=1), "NUL"),
    "description over 4096 bytes": (
        _payload([_record(1, props=[_prop(2, b"x" * 4097)])], root=1),
        "4096",
    ),
    "confidence not one byte": (
        _payload([_record(1, props=[_prop(0x8000, b"\x01\x02")])], root=1),
        "confidence",
    ),
    **{
        f"property {pid:#x} of {len(raw)} bytes": (
            _payload([_record(1, props=[_prop(pid, raw)])], root=1),
            "bytes, not 4",
        )
        for pid in (4, 5, 6, 0x8002)
        for raw in (b"", b"\x01", b"\x01\x00\x00\x00\x00")
    },
    "nothing omitted, said": (
        _payload([_record(1, props=[_prop(0x8002, bytes(4))])], root=1),
        "children_omitted of 0",
    ),
    # the record's own fields
    "reserved record_flags bit": (
        _payload([_record(1, flags=2)], root=1),
        "reserved record_flags",
    ),
    "bounds without the flag": (
        _payload([_record(1, bounds=(0, 0, 5, 5))], root=1),
        "no bounds but nonzero",
    ),
    # bounds
    "too many states": (_payload([_record(1, states=list(range(65)))], root=1), "65 states"),
    "too many properties": (
        _payload([_record(1, props=[_prop(0x100 + i, b"") for i in range(65)])], root=1),
        "65 properties",
    ),
    "too many nodes": (_payload([], root=1, count=65537), "65536-node bound"),
    # child_count 100 in a record that ends right after it
    "children past the record": (
        _payload(
            [struct.pack("<I", 36) + struct.pack("<IIIiiIIII", 1, 18, 0, 0, 0, 0, 0, 0, 100)],
            root=1,
        ),
        "run past the end",
    ),
}


@pytest.mark.parametrize("case", sorted(MALFORMED))
def test_malformed_payload_is_rejected_whole(case: str) -> None:
    payload, needle = MALFORMED[case]
    with pytest.raises(MalformedTree, match=needle):
        decode_tree(payload)


def test_sixty_four_properties_are_within_the_bound() -> None:
    # "too many properties" is a bound test only if one fewer passes. (The
    # states bound has no such twin: node_state has 21 entries, so no valid
    # record carries 64 distinct states, and the "65 states" message above
    # shows the bound fired before any value was looked at.)
    props = [_prop(0x100 + i, b"") for i in range(64)]
    assert decode_tree(_payload([_record(1, props=props)], root=1)).root is not None


def test_the_whole_trees_properties_are_bounded_unknown_ones_included() -> None:
    # 524288 is 8192 records of 64; one property more is one too many, and
    # nothing but this bound says so.
    props = [_prop(0x100 + i, b"") for i in range(64)]
    full = [_record(i, props=props) for i in range(2, 8194)]
    kids = list(range(2, 8194))
    assert decode_tree(_payload([_record(1, children=kids), *full], root=1)).root is not None
    over = _payload([_record(1, children=kids, props=props[:1]), *full], root=1)
    with pytest.raises(MalformedTree, match="524288 properties"):
        decode_tree(over)


def test_payload_over_16_mib_is_rejected_before_parsing() -> None:
    payload = _tree3() + b"\x00" * (16 * 1024 * 1024)
    with pytest.raises(MalformedTree, match="16777216-byte bound"):
        decode_tree(payload)


def test_unknown_property_ids_are_skipped_not_rejected() -> None:
    # The page lets the property set grow inside canonical_v1: an id this
    # reader does not know is skipped, including one in the extension
    # namespace and one above it.
    payload = _payload(
        [
            _record(
                1,
                props=[
                    _prop(1, b"Search"),
                    _prop(0x7000, b"anything"),
                    _prop(0x8001, b"\x00" * 9),
                    _prop(0x10000, b""),
                ],
            )
        ],
        root=1,
    )
    node = decode_tree(payload).find(name="Search")
    assert node is not None and node.role == NodeRole.BUTTON


def test_an_empty_name_is_present_and_distinct_from_absent() -> None:
    tree = decode_tree(
        _payload([_record(1, children=[2]), _record(2, props=[_prop(1, b"")])], root=1)
    )
    assert tree[1].name is None and tree[2].name == ""
    assert tree.find(name="") is tree[2]


def test_a_deep_tree_does_not_hit_the_recursion_limit() -> None:
    depth = 5000
    records = [_record(i, children=[i + 1] if i < depth else []) for i in range(1, depth + 1)]
    tree = decode_tree(_payload(records, root=1))
    assert len(tree) == depth
    assert [n.id for n in tree] == list(range(1, depth + 1))


def test_negative_origin_and_bounds_center() -> None:
    tree = decode_tree(_payload([_record(1, flags=1, bounds=(-10, -4, 21, 9))], root=1))
    bounds = tree.root.bounds
    assert (bounds.x, bounds.y, bounds.width, bounds.height) == (-10, -4, 21, 9)
    assert bounds.center == (0, 0)


def test_a_tree_is_immutable() -> None:
    tree = decode_tree(_tree3())
    with pytest.raises(TypeError):
        tree.nodes[4] = tree.root  # type: ignore[index]
    with pytest.raises(AttributeError):
        tree.root.name = "changed"  # type: ignore[misc]


# ---------------------------------------------------------------------------
# 3. Rows that are not in the tree
# ---------------------------------------------------------------------------

_POSITION, _SIZE, _ROW_COUNT, _OMITTED = 4, 5, 6, 0x8002


def _u32(pid: int, value: int | None) -> list[bytes]:
    return [] if value is None else [_prop(pid, struct.pack("<I", value))]


def _list(
    present: int,
    *,
    size: int | None = None,
    count: int | None = None,
    omitted: int | None = None,
    role: NodeRole = NodeRole.LIST,
    row: NodeRole = NodeRole.LIST_ITEM,
):
    """A window (1) with one list (2) of `present` rows from place 100."""
    rows = range(3, 3 + present)
    props = _u32(_SIZE, size) + _u32(_ROW_COUNT, count) + _u32(_OMITTED, omitted)
    records = [
        _record(1, role=NodeRole.WINDOW, children=[2]),
        _record(2, role=role, children=list(rows), props=[_prop(1, b"Contacts"), *props]),
    ]
    for place, node_id in enumerate(rows, 100):
        name = _prop(1, b"Row %d" % place)
        records.append(_record(node_id, role=row, props=[name, *_u32(_POSITION, place)]))
    return decode_tree(_payload(records, root=1))


def test_a_virtualized_list_says_20_of_500() -> None:
    tree = _list(20, size=500)
    rows = tree[2].rows
    assert (rows.present, rows.total, str(rows)) == (20, 500, "20 of 500")
    assert rows.state is Completeness.PARTIAL and rows.state == "partial"
    assert [n.position_in_set for n in tree.children(tree[2])] == list(range(100, 120))
    assert tree.partial == (tree[2],)
    assert tree[1].rows is None and tree[3].rows is None


def test_a_list_that_gives_every_row_is_complete() -> None:
    tree = _list(20, size=20)
    assert tree[2].rows.state is Completeness.COMPLETE
    assert str(tree[2].rows) == "20 of 20" and tree.partial == ()


@pytest.mark.parametrize("total", [None, 0, 19])
def test_a_list_nothing_is_said_of_is_unknown_never_complete(total: int | None) -> None:
    # No total, and a total under the rows that are there, which is none.
    tree = _list(20, size=total)
    assert tree[2].rows.state is Completeness.UNKNOWN and tree.partial == ()
    assert _list(0).root is not None and _list(0)[2].rows.state is Completeness.UNKNOWN


def test_a_table_takes_its_row_count_and_a_list_its_size() -> None:
    table = {"role": NodeRole.TABLE, "row": NodeRole.ROW}
    assert str(_list(4, count=60, **table)[2].rows) == "4 of 60"
    assert _list(4, size=4, **table)[2].rows.state is Completeness.UNKNOWN
    assert _list(4, count=4)[2].rows.state is Completeness.UNKNOWN


def test_a_table_of_cells_with_no_rows_is_unknown() -> None:
    # GTK 3 hangs a tree view's cells on the table itself.
    tree = _list(120, count=60, role=NodeRole.TABLE, row=NodeRole.CELL)
    assert tree[2].rows.state is Completeness.UNKNOWN and tree.partial == ()


def test_a_tree_the_shim_cut_is_partial() -> None:
    # A list the shim read the start of, whatever the app says of it...
    for size in (None, 20, 500):
        tree = _list(20, size=size, omitted=480)
        assert tree[2].rows.state is Completeness.PARTIAL and tree.partial == (tree[2],)
    # ...one a group of whose rows was cut, which cuts the list...
    group = _payload(
        [
            _record(1, role=NodeRole.LIST, children=[2], props=_u32(_SIZE, 1)),
            _record(2, role=NodeRole.GROUP, children=[3], props=_u32(_OMITTED, 7)),
            _record(3, role=NodeRole.LIST_ITEM),
        ],
        root=1,
    )
    tree = decode_tree(group)
    assert tree[1].rows.state is Completeness.PARTIAL and tree.partial == (tree[1], tree[2])
    # ...and any other node: 65,536 nodes, and 4,465 the mirror had no room for.
    kids = list(range(2, 65537))
    records = [_record(1, role=NodeRole.WINDOW, children=kids, props=_u32(_OMITTED, 4465))]
    tree = decode_tree(_payload(records + [_record(i) for i in kids], root=1))
    assert len(tree) == 65536 and tree.partial == (tree.root,)
    assert tree.root.children_omitted == 4465 and tree.root.rows is None


def test_a_trees_rows_and_a_rows_own_rows_are_counted_apart() -> None:
    tree = decode_tree(
        _payload(
            [
                _record(1, role=NodeRole.TREE, children=[2, 6], props=_u32(_SIZE, 2)),
                _record(2, role=NodeRole.TREE_ITEM, children=[3], props=_u32(_SIZE, 9)),
                _record(3, role=NodeRole.GROUP, children=[4, 5]),
                _record(4, role=NodeRole.TREE_ITEM),
                _record(5, role=NodeRole.TREE_ITEM),
                _record(6, role=NodeRole.TREE_ITEM),
            ],
            root=1,
        )
    )
    assert (str(tree[1].rows), tree[1].rows.state) == ("2 of 2", "complete")
    assert (str(tree[2].rows), tree[2].rows.state) == ("2 of 9", "partial")
    assert tree[6].rows is None and tree.partial == (tree[2],)


def test_a_lookup_that_finds_nothing_names_the_partial_lists() -> None:
    tree = _list(20, size=500)
    with pytest.warns(PartialSearch, match="name='Row 7'.*list 'Contacts'> .20 of 500") as said:
        assert tree.find(name="Row 7") is None
    assert said[0].message.lists == tree.partial
    assert said[0].filename == __file__  # it points at the caller
    with pytest.warns(PartialSearch):
        assert tree.find_all("button") == []
    with pytest.warns(PartialSearch):
        assert tree.find("list_item", nth=20) is None
    cut = _list(20, omitted=480)
    with pytest.warns(PartialSearch, match="20 of unknown rows"):
        assert cut.find(name="Row 7") is None


def test_a_lookup_within_a_node_names_only_the_lists_it_looked_in() -> None:
    cut = [*_u32(_OMITTED, 9)]
    records = [
        _record(1, children=[2, 4]),
        _record(2, children=[3]),
        _record(3, role=24, props=cut),
        _record(4, children=[5]),
        _record(5, role=24, props=cut),
    ]
    tree = decode_tree(_payload(records, root=1))
    assert tree.partial == (tree[3], tree[5])
    for within, lists in ((tree[2], (tree[3],)), (tree[5], (tree[5],)), (tree[1], tree.partial)):
        with pytest.warns(PartialSearch) as said:
            assert tree.find(name="Row 7", within=within) is None
        assert said[0].message.lists == lists

    whole = [_record(1, children=[2, 3]), _record(2, role=24, props=cut), _record(3)]
    tree = decode_tree(_payload(whole, root=1))
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        assert tree.find(name="Row 7", within=tree[3]) is None


def test_a_long_list_name_is_cut_in_the_warning() -> None:
    lists = [_record(2, role=24, props=[_prop(1, b"x" * 4096), *_u32(_OMITTED, 9)])]
    tree = decode_tree(_payload([_record(1, children=[2]), *lists], root=1))
    with pytest.warns(PartialSearch) as said:
        tree.find(name="absent")
    assert len(str(said[0].message)) < 250 and said[0].message.lists[0] is tree[2]


def test_no_warning_for_a_match_or_for_a_tree_nothing_is_missing_from() -> None:
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        tree = _list(20, size=500)
        assert tree.find(name="Row 119") is tree[22]
        assert tree.find("list_item", nth=19) is tree[22]
        assert len(tree.find_all("list_item")) == 20
        # Unknown is not known to lack a row: naming every such list on every
        # miss would say it of most lists there are. `rows.state` says it.
        for whole in (_list(20, size=20), _list(20)):
            assert whole.find(name="Row 7") is None and whole.find_all("button") == []


# ---------------------------------------------------------------------------
# 4. accept_synthetic, defaulted off
# ---------------------------------------------------------------------------


def _synthetic_payload() -> bytes:
    return _payload(
        [
            _record(1, children=[2, 3]),
            _record(2, props=[_prop(1, b"Search")]),
            _record(3, states=[0x8001], props=[_prop(1, b"Search"), _prop(0x8000, b"\xc8")]),
        ],
        root=1,
    )


def test_a_synthetic_node_is_refused_by_default() -> None:
    with pytest.raises(MalformedTree, match="did not accept synthetic"):
        decode_tree(_synthetic_payload())


def test_accept_synthetic_admits_the_node_and_its_confidence() -> None:
    tree = decode_tree(_synthetic_payload(), accept_synthetic=True)
    assert tree.accept_synthetic is True
    synthetic = tree[3]
    assert NodeState.SYNTHETIC in synthetic.states and synthetic.confidence == 200
    # With it, a synthetic node is an ordinary candidate, so the two
    # "Search" buttons are ambiguous rather than silently ranked: ranking is
    # E2.4's to decide.
    with pytest.raises(AmbiguousMatch):
        tree.find("button", "Search")


def test_in_transition_is_an_ordinary_state() -> None:
    tree = decode_tree(_payload([_record(1, states=[0, 0x8000])], root=1))
    assert tree.root.states == {NodeState.FOCUSED, NodeState.IN_TRANSITION}
