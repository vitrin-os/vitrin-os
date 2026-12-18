# SPDX-License-Identifier: Apache-2.0
"""`vitrin_os.tree.TreeCache`: deltas applied, refused whole, and held nodes.

Three groups:

1. **The golden delta vectors** (`tests/golden/tree_deltas.txt`), written by
   the reference writer and differ in `crates/vitrin-protocol` (whose own
   test regenerates the file and fails when it is stale). Each chain starts
   from a full tree and applies one delta per step; after **every** step the
   cache's canonical encoding must equal the core's bytes for that tree, and
   its SHA-256 the core's hash. Then every refusal vector must be refused,
   and must leave the held tree exactly as it was.
2. **Held nodes** (`NodeRef`): a removed node raises `NodeInvalidated`; a
   moved, reparented or renamed one resolves, with its new geometry.
3. **Resync**: what to ask with, and that a refused delta changes nothing.
"""

from __future__ import annotations

import hashlib
import struct
from pathlib import Path

import pytest

from vitrin_os import MalformedTree, NodeInvalidated, NodeRole, decode_tree
from vitrin_os.tree import TreeCache

VECTORS = Path(__file__).resolve().parent / "golden" / "tree_deltas.txt"


def _vectors() -> tuple[list[list[tuple[str, int, bytes]]], list[tuple[str, int, bytes, bytes]]]:
    chains: list[list[tuple[str, int, bytes]]] = []
    base: tuple[int, bytes] | None = None
    refusals: list[tuple[str, int, bytes, bytes]] = []
    for line in VECTORS.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        word, *rest = line.split()
        if word == "chain":
            chains.append([])
        elif word in ("full", "tree"):
            chains[-1].append((word, int(rest[0]), bytes.fromhex(rest[1])))
        elif word == "delta":
            chains[-1].append((word, 0, bytes.fromhex(rest[0])))
        elif word == "base":
            base = (int(rest[0]), bytes.fromhex(rest[1]))
        elif word == "refuse":
            assert base is not None, "a refusal before any base"
            refusals.append((rest[0], *base, bytes.fromhex(rest[1])))
        else:
            raise AssertionError(f"unknown vector line {word!r}")
    return chains, refusals


CHAINS, REFUSALS = _vectors()

# The reference generator draws states from every node_state, `synthetic`
# included, so the vectors are replayed by an observer that accepted them.
SYNTHETIC = True


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


# ---------------------------------------------------------------------------
# 1. The golden vectors
# ---------------------------------------------------------------------------


def test_the_vectors_cover_what_the_generator_promises() -> None:
    # The Rust side asserts the coverage while it writes the file; this is the
    # cheap check that the file read here is that file and not a stub.
    assert len(CHAINS) == 6
    steps = sum(1 for chain in CHAINS for word, _, _ in chain if word == "delta")
    assert steps == 6 * 12
    kinds = set()
    for chain in CHAINS:
        for word, _, payload in chain:
            if word == "delta":
                kinds |= _op_kinds(payload)
    assert kinds == {1, 2, 3, 4}
    assert len(REFUSALS) >= 20


def _op_kinds(payload: bytes) -> set[int]:
    op_count = struct.unpack_from("<I", payload, 20)[0]
    pos, kinds = 24, set()
    for _ in range(op_count):
        op_len, kind = struct.unpack_from("<II", payload, pos)
        kinds.add(kind)
        pos += 4 + op_len
    return kinds


@pytest.mark.parametrize("chain", range(len(CHAINS)), ids=lambda i: f"chain{i + 1}")
def test_replaying_a_chain_reaches_the_cores_bytes_at_every_step(chain: int) -> None:
    steps = CHAINS[chain]
    word, version, full = steps[0]
    assert word == "full"
    cache = TreeCache()
    cache.take_full(full, version, accept_synthetic=SYNTHETIC)
    assert cache.canonical() == full
    for index in range(1, len(steps), 2):
        (_, _, delta), (word, version, expected) = steps[index], steps[index + 1]
        assert word == "tree"
        tree = cache.take_delta(delta, version, accept_synthetic=SYNTHETIC)
        assert cache.version == version
        assert _sha(cache.canonical()) == _sha(expected), f"step {index // 2}"
        assert cache.canonical() == expected
        # The exposed tree is the one a full tree at this version decodes to.
        assert [n.id for n in tree] == [n.id for n in _decode(expected)]
        assert list(tree) == list(_decode(expected))


def _decode(payload: bytes):
    return decode_tree(payload, accept_synthetic=SYNTHETIC)


@pytest.mark.parametrize(
    "name,version,full,payload", REFUSALS, ids=[name for name, *_ in REFUSALS]
)
def test_every_refusal_vector_is_refused_whole(
    name: str, version: int, full: bytes, payload: bytes
) -> None:
    cache = TreeCache()
    held = cache.take_full(full, version, accept_synthetic=SYNTHETIC)
    # tree_ready says the version the delta's own header does, so the rule
    # the vector names is the only thing that can refuse it.
    served = struct.unpack_from("<I", payload, 12)[0] if payload[:4] == b"VTRD" else 11
    with pytest.raises(MalformedTree):
        cache.take_delta(payload, served, accept_synthetic=SYNTHETIC)
    # Nothing of the held tree moved: same version, same object, same bytes.
    assert cache.version == version
    assert cache.tree is held
    assert cache.canonical() == full


def test_a_vector_delta_is_refused_against_any_other_held_version() -> None:
    _, version, full = CHAINS[0][0]
    _, _, delta = CHAINS[0][1]
    cache = TreeCache()
    cache.take_full(full, version + 1, accept_synthetic=SYNTHETIC)
    with pytest.raises(MalformedTree, match="base_version"):
        cache.take_delta(delta, CHAINS[0][2][1], accept_synthetic=SYNTHETIC)


def test_one_flipped_byte_never_yields_a_tree_the_core_did_not_send() -> None:
    # Every byte of one real delta, flipped: each result is either refused or
    # a tree that passes every rule of a full tree (the reader never
    # mis-applies into something malformed, and never raises anything else).
    _, version, full = CHAINS[1][0]
    _, _, delta = CHAINS[1][1]
    target = CHAINS[1][2][1]
    for at in range(len(delta)):
        broken = bytearray(delta)
        broken[at] ^= 0x41
        cache = TreeCache()
        cache.take_full(full, version, accept_synthetic=SYNTHETIC)
        try:
            tree = cache.take_delta(bytes(broken), target, accept_synthetic=SYNTHETIC)
        except MalformedTree:
            assert cache.canonical() == full
            continue
        assert _decode(cache.canonical()) is not None
        assert len(tree) == len(_decode(cache.canonical()))


# ---------------------------------------------------------------------------
# 2. Held nodes
# ---------------------------------------------------------------------------
# Built with struct.pack from the page's tables, as test_tree.py does.


def _record(node_id: int, role: NodeRole, children=(), bounds=None, name=None) -> bytes:
    flags, (x, y, w, h) = (1, bounds) if bounds else (0, (0, 0, 0, 0))
    body = struct.pack("<IIIiiII", node_id, role, flags, x, y, w, h)
    body += struct.pack("<I", 0)  # states
    body += struct.pack("<I", len(children)) + b"".join(struct.pack("<I", c) for c in children)
    props = b""
    count = 0
    if name is not None:
        raw = name.encode()
        props += struct.pack("<II", 1, len(raw)) + raw
        count = 1
    body += struct.pack("<I", count) + props
    return struct.pack("<I", len(body)) + body


def _full(root: int, *records: bytes) -> bytes:
    return b"VTRE" + struct.pack("<III", 1, len(records), root) + b"".join(records)


def _delta(base: int, version: int, root: int, *ops: tuple[int, bytes]) -> bytes:
    out = b"VTRD" + struct.pack("<IIIII", 1, base, version, root, len(ops))
    for kind, fields in ops:
        out += struct.pack("<II", 4 + len(fields), kind) + fields
    return out


def _splice(parent: int, index: int, delete: int, *ids: int) -> tuple[int, bytes]:
    return 1, struct.pack("<IIII", parent, index, delete, len(ids)) + b"".join(
        struct.pack("<I", i) for i in ids
    )


def _remove(node_id: int) -> tuple[int, bytes]:
    return 2, struct.pack("<I", node_id)


def _patch_bounds(node_id: int, x: int, y: int, w: int, h: int) -> tuple[int, bytes]:
    return 4, struct.pack("<IIIiiII", node_id, 2, 1, x, y, w, h) + struct.pack("<II", 0, 0)


def _patch_name(node_id: int, name: str) -> tuple[int, bytes]:
    raw = name.encode()
    return 4, struct.pack("<II", node_id, 0) + struct.pack("<III", 1, 1, len(raw)) + raw + (
        struct.pack("<I", 0)
    )


# window 1 -> [group 2 -> [button 3 "OK"], button 4 "Cancel"]
FORM = _full(
    1,
    _record(1, NodeRole.WINDOW, (2, 4), (0, 0, 400, 300)),
    _record(2, NodeRole.GROUP, (3,), (10, 10, 200, 100)),
    _record(3, NodeRole.BUTTON, (), (20, 20, 80, 30), "OK"),
    _record(4, NodeRole.BUTTON, (), (300, 250, 80, 30), "Cancel"),
)


def _form() -> TreeCache:
    cache = TreeCache()
    cache.take_full(FORM, 5, accept_synthetic=False)
    return cache


def test_a_removed_node_raises_node_invalidated() -> None:
    cache = _form()
    cancel = cache.ref(cache.tree.find("button", "Cancel"))
    assert cancel.resolve().name == "Cancel"
    cache.take_delta(_delta(5, 6, 1, _splice(1, 1, 1), _remove(4)), 6, accept_synthetic=False)
    with pytest.raises(NodeInvalidated) as raised:
        cancel.resolve()
    assert raised.value.node_id == 4 and raised.value.version == 6
    with pytest.raises(NodeInvalidated):
        _ = cancel.bounds
    # A held node in the removed subtree goes with it.
    cache = _form()
    ok = cache.ref(cache.tree.find("button", "OK"))
    cache.take_delta(_delta(5, 6, 1, _splice(1, 0, 1), _remove(2)), 6, accept_synthetic=False)
    with pytest.raises(NodeInvalidated):
        ok.resolve()


def test_a_moved_node_resolves_with_its_new_geometry() -> None:
    cache = _form()
    ok = cache.ref(cache.tree.find("button", "OK"))
    cache.take_delta(
        _delta(5, 7, 1, _patch_bounds(3, 220, 140, 80, 30)), 7, accept_synthetic=False
    )
    assert ok.bounds is not None and (ok.bounds.x, ok.bounds.y) == (220, 140)
    assert ok.bounds.center == (260, 155)


def test_a_reparented_and_renamed_node_is_the_same_node() -> None:
    # OK moves out of its group to the window, and is renamed: the same id,
    # the same element.
    cache = _form()
    ok = cache.ref(cache.tree.find("button", "OK"))
    cache.take_delta(
        _delta(5, 8, 1, _splice(1, 2, 0, 3), _splice(2, 0, 1), _patch_name(3, "Done")),
        8,
        accept_synthetic=False,
    )
    node = ok.resolve()
    assert node.name == "Done"
    assert cache.tree.parent(node) is cache.tree.root
    assert cache.tree.find("button", "OK") is None


def test_a_held_id_that_changed_role_is_not_resolved() -> None:
    # Ids never change role; a reader that saw one would be holding a stale
    # reference re-bound to another element, so it refuses to resolve it.
    cache = _form()
    cancel = cache.ref(cache.tree.find("button", "Cancel"))
    role_patch = 4, struct.pack("<III", 4, 1, NodeRole.LINK) + struct.pack("<II", 0, 0)
    cache.take_delta(_delta(5, 6, 1, role_patch), 6, accept_synthetic=False)
    with pytest.raises(NodeInvalidated, match="never changes role"):
        cancel.resolve()


def test_a_full_tree_resync_keeps_held_nodes_by_id() -> None:
    # A resync is a full tree; a held node that is still in it resolves.
    cache = _form()
    ok = cache.ref(cache.tree.find("button", "OK"))
    moved = _full(
        1,
        _record(1, NodeRole.WINDOW, (2,), (0, 0, 400, 300)),
        _record(2, NodeRole.GROUP, (3,), (10, 10, 200, 100)),
        _record(3, NodeRole.BUTTON, (), (40, 40, 80, 30), "OK"),
    )
    cache.take_full(moved, 9, accept_synthetic=False)
    assert ok.bounds is not None and ok.bounds.x == 40


# ---------------------------------------------------------------------------
# 3. Resync
# ---------------------------------------------------------------------------


def test_what_to_ask_with() -> None:
    cache = TreeCache()
    assert cache.since_version(accept_synthetic=False) == 0
    cache.take_full(FORM, 5, accept_synthetic=False)
    assert cache.since_version(accept_synthetic=False) == 5
    # A tree read without synthetic nodes is no base for one that may have
    # them, so a change of accept_synthetic asks for a full tree.
    assert cache.since_version(accept_synthetic=True) == 0
    cache.reset()
    assert cache.since_version(accept_synthetic=False) == 0


def test_a_delta_with_no_tree_held_is_refused() -> None:
    with pytest.raises(MalformedTree, match="holds no tree"):
        TreeCache().take_delta(_delta(5, 6, 1), 6, accept_synthetic=False)


def test_a_delta_whose_version_is_not_tree_readys_is_refused() -> None:
    cache = _form()
    with pytest.raises(MalformedTree, match="not tree_ready's"):
        cache.take_delta(_delta(5, 6, 1), 7, accept_synthetic=False)
    assert cache.version == 5


def test_the_empty_delta_restamps_the_held_tree() -> None:
    cache = _form()
    before = cache.tree
    tree = cache.take_delta(_delta(5, 9, 1), 9, accept_synthetic=False)
    assert cache.version == 9
    assert list(tree) == list(before)
    assert cache.canonical() == FORM
