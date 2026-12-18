# SPDX-License-Identifier: Apache-2.0
"""The semantic tree: a ``canonical_v1`` deserializer and ``find``.

**A second, independent implementation of the payload (decision D8).** This
module is written against docs/protocol/12-semantic-nodes.md, "The payload:
canonical_v1", and against nothing in ``crates/vitrin-protocol`` or the
shim's serializer. Two implementations of one format that were each written
from the page are what keep the page honest: a symmetric misreading would
have to be made twice, independently, to go unnoticed. The golden payloads
in ``tests/vectors.py`` (the page's two worked examples) and the shim's
normalization fixtures under ``tests/golden/a11y/`` are what hold the two to
the same bytes.

**A reader rejects the whole payload** unless every well-formedness rule on
the page holds, and every bound: :class:`~vitrin_os.errors.MalformedTree`,
never a partial tree.

**``find`` and ``find_all``** look a node up by role, by name, or by both,
over the tree in document order (pre-order from the root, children in the
order their parent lists them):

* ``find`` returning nothing is a **return value** (``None``), not an
  exception. An element that is not there yet is ordinary for an agent.
* ``find`` that matches more than one node **raises**
  :class:`~vitrin_os.errors.AmbiguousMatch` unless ``nth=`` says which match
  is meant. Picking one silently would let an agent act on the wrong element
  with the human's authority (fail-closed ambiguity).
* A role that is not in the vocabulary raises :class:`ValueError`: a typo is
  the caller's bug, and answering it with "no match" would hide it forever.

**Bounds are in the surface's buffer coordinates**, exactly as the shim
pushed them. The core serves the payload without parsing it in E2.1, so it
does not translate them into the realm view's coordinates (the space of
``frame_ready`` and of actuation); docs/protocol/06-vitrin_view.md says so,
and E2.2 is where that changes. Where the surface fills the view at its
origin the two spaces coincide; elsewhere they do not, and this module does
not pretend otherwise.

**``accept_synthetic`` is carried now and defaults off.** A node with the
``synthetic`` state was inferred from pixels (E2.4), and an agent sees one
only if it asked. A tree decoded without ``accept_synthetic`` that carries one
is rejected, so E2.4 fills this slot rather than changing a default in a
released SDK.
"""

from __future__ import annotations

import struct
from collections.abc import Iterator, Mapping
from dataclasses import dataclass
from types import MappingProxyType

from . import protocol
from .errors import AmbiguousMatch, MalformedTree
from .protocol import NodeProperty, NodeRole, NodeState

__all__ = ["Bounds", "Node", "Tree", "decode_tree"]

_U32 = struct.Struct("<I")
_HEADER = struct.Struct("<4sIII")  # magic, format, node_count, root
# id, role, record_flags, x, y, width, height: the fixed part of a record.
_RECORD_FIXED = struct.Struct("<IIIiiII")
_HAS_BOUNDS = 1

# The page's string properties. Each is UTF-8, at most 4096 bytes, no NUL.
_STRING_PROPERTIES = {
    NodeProperty.NAME: "name",
    NodeProperty.DESCRIPTION: "description",
    NodeProperty.VALUE: "value",
}
_ROLES_BY_NAME = {member.name.lower(): member for member in NodeRole}


@dataclass(frozen=True, slots=True)
class Bounds:
    """A node's rectangle, in the surface's **buffer** coordinates.

    Not the realm view's: see this module's docstring. ``center`` is the
    integer midpoint, rounded towards the origin.
    """

    x: int
    y: int
    width: int
    height: int

    @property
    def center(self) -> tuple[int, int]:
        return (self.x + self.width // 2, self.y + self.height // 2)


@dataclass(frozen=True, slots=True)
class Node:
    """One node of a semantic tree, as its record carried it.

    ``id`` is unique within one payload and means nothing across payloads:
    identity across trees is E2.2's, and it is core-owned. ``name``,
    ``description`` and ``value`` are ``None`` when the record has no such
    property, which is not the same as an empty string. ``confidence`` is
    the reserved E2.4 byte, present only on a synthetic node's record.
    """

    id: int
    role: NodeRole
    states: frozenset[NodeState]
    bounds: Bounds | None
    children: tuple[int, ...]
    name: str | None = None
    description: str | None = None
    value: str | None = None
    confidence: int | None = None

    def __repr__(self) -> str:
        label = f" {self.name!r}" if self.name is not None else ""
        return f"<Node {self.id} {self.role.name.lower()}{label}>"


class Tree:
    """A decoded semantic tree: immutable, fd-free, in document order.

    Built only by :func:`decode_tree`, which has checked every rule of the
    format, so a ``Tree`` always has exactly one root (or none, for the empty
    tree), every node is reachable from it, and every node has one parent.
    Iterating yields the nodes in document order; ``tree[id]`` looks one up
    by its payload id.
    """

    __slots__ = ("_nodes", "_order", "_parents", "_root", "accept_synthetic")

    def __init__(
        self,
        *,
        nodes: Mapping[int, Node],
        order: tuple[Node, ...],
        parents: Mapping[int, int],
        root: Node | None,
        accept_synthetic: bool,
    ) -> None:
        self._nodes = MappingProxyType(dict(nodes))
        self._order = order
        self._parents = MappingProxyType(dict(parents))
        self._root = root
        #: Whether this tree was decoded for an observer that accepts
        #: synthetic nodes. Without it no node of this tree is synthetic.
        self.accept_synthetic = accept_synthetic

    @property
    def root(self) -> Node | None:
        """The root node, or ``None`` for the empty tree."""
        return self._root

    @property
    def nodes(self) -> Mapping[int, Node]:
        """Every node by its payload id (read-only)."""
        return self._nodes

    def __len__(self) -> int:
        return len(self._order)

    def __iter__(self) -> Iterator[Node]:
        return iter(self._order)

    def __getitem__(self, node_id: int) -> Node:
        return self._nodes[node_id]

    def __contains__(self, node_id: object) -> bool:
        return node_id in self._nodes

    def parent(self, node: Node) -> Node | None:
        """``node``'s parent, or ``None`` for the root."""
        parent_id = self._parents.get(self._own(node).id)
        return None if parent_id is None else self._nodes[parent_id]

    def children(self, node: Node) -> tuple[Node, ...]:
        """``node``'s children, in document order."""
        return tuple(self._nodes[c] for c in self._own(node).children)

    def find_all(self, role: NodeRole | str | None = None, name: str | None = None) -> list[Node]:
        """Every node matching ``role`` and ``name``, in document order.

        ``role`` is a :class:`~vitrin_os.protocol.NodeRole` or its name as the
        schema page spells it (``"button"``, ``"password_input"``); it matches
        that role exactly. ``name`` matches the node's ``name`` property
        exactly, case and whitespace included. Leaving one out means "any".
        At least one of the two is required, because a lookup that names
        nothing is not a lookup. No match is an empty list.
        """
        wanted_role = _resolve_role(role) if role is not None else None
        if wanted_role is None and name is None:
            raise TypeError("find needs a role, a name, or both")
        if name is not None and not isinstance(name, str):
            raise TypeError(f"name must be a str, not {type(name).__name__}")
        return [
            node
            for node in self._order
            if (wanted_role is None or node.role == wanted_role)
            and (name is None or node.name == name)
        ]

    def find(
        self,
        role: NodeRole | str | None = None,
        name: str | None = None,
        *,
        nth: int | None = None,
    ) -> Node | None:
        """The one node matching ``role`` and ``name``, or ``None``.

        Matching is exactly :meth:`find_all`'s. Then:

        * no match returns ``None``;
        * one match returns it;
        * more than one raises :class:`~vitrin_os.errors.AmbiguousMatch`,
          unless ``nth`` is given: ``nth=0`` is the first match in document
          order, ``nth=1`` the second, and an ``nth`` past the last match
          returns ``None``, like any other lookup that finds nothing.
        """
        if nth is not None and (isinstance(nth, bool) or not isinstance(nth, int) or nth < 0):
            raise ValueError(f"nth must be a non-negative int, not {nth!r}")
        matches = self.find_all(role, name)
        if nth is not None:
            return matches[nth] if nth < len(matches) else None
        if not matches:
            return None
        if len(matches) > 1:
            raise AmbiguousMatch(
                f"{len(matches)} nodes match {_describe(role, name)}: "
                + ", ".join(repr(m) for m in matches[:8])
                + (", ..." if len(matches) > 8 else "")
                + "; narrow the lookup or pass nth= to choose one in document order",
                tuple(matches),
            )
        return matches[0]

    def _own(self, node: Node) -> Node:
        mine = self._nodes.get(node.id)
        if mine is not node:
            raise ValueError(f"{node!r} is not a node of this tree")
        return mine

    def __repr__(self) -> str:
        return f"<Tree {len(self)} nodes>"


def _resolve_role(role: NodeRole | str) -> NodeRole:
    if isinstance(role, NodeRole):
        return role
    if isinstance(role, str):
        member = _ROLES_BY_NAME.get(role)
        if member is None:
            raise ValueError(
                f"{role!r} is not a node_role: roles are the schema page's "
                "snake_case names, such as 'button' or 'text_input'"
            )
        return member
    # A bare int is refused on purpose: role values are Vitrin's, and an int
    # copied from AccessKit's own discriminants, or from the role numbers of
    # the accessibility stack the shim reads, would look valid and mean
    # something else.
    raise TypeError(f"role must be a NodeRole or its name, not {type(role).__name__}")


def _describe(role: NodeRole | str | None, name: str | None) -> str:
    parts = []
    if role is not None:
        parts.append(f"role={_resolve_role(role).name.lower()}")
    if name is not None:
        parts.append(f"name={name!r}")
    return " ".join(parts)


class _Reader:
    """Bounds-checked little-endian reads over one byte range."""

    __slots__ = ("_data", "_end", "_pos")

    def __init__(self, data: memoryview, start: int, end: int) -> None:
        self._data = data
        self._pos = start
        self._end = end

    @property
    def remaining(self) -> int:
        return self._end - self._pos

    def take(self, count: int, what: str) -> memoryview:
        if count > self.remaining:
            raise MalformedTree(f"{what} runs past the end of its record")
        out = self._data[self._pos : self._pos + count]
        self._pos += count
        return out

    def u32(self, what: str) -> int:
        return _U32.unpack(self.take(4, what))[0]

    def fixed(self) -> tuple[int, int, int, int, int, int, int]:
        return _RECORD_FIXED.unpack(self.take(_RECORD_FIXED.size, "a record's fixed fields"))


def decode_tree(payload: bytes, *, accept_synthetic: bool = False) -> Tree:
    """Decode one ``canonical_v1`` payload, or raise :class:`MalformedTree`.

    Every rule of the page's "What makes a payload well-formed" is checked,
    and every bound of "Bounds that hold the core's memory": a payload that
    breaks one is rejected whole. Property ids this SDK does not know are
    skipped, which is how the property set grows inside ``canonical_v1``;
    roles and states it does not know are not, because the page allows that
    for properties only.

    ``accept_synthetic`` says whether the observer asked for synthetic nodes
    (E2.4). Without it, a node carrying the ``synthetic`` state is a reason
    to reject the payload: the observer did not agree to see one.
    """
    data = memoryview(bytes(payload))
    size = len(data)
    if size > protocol.MAX_TREE_BYTES:
        raise MalformedTree(
            f"payload of {size} bytes is over the {protocol.MAX_TREE_BYTES}-byte bound"
        )
    if size < _HEADER.size:
        raise MalformedTree(f"payload of {size} bytes is shorter than the 16-byte header")
    magic, fmt, node_count, root_id = _HEADER.unpack_from(data, 0)
    if magic != protocol.TREE_MAGIC:
        raise MalformedTree(f"magic is {bytes(magic)!r}, not {protocol.TREE_MAGIC!r}")
    if fmt != protocol.TreeFormat.CANONICAL_V1:
        raise MalformedTree(f"format is {fmt}, not canonical_v1 (1)")
    if node_count > protocol.MAX_TREE_NODES:
        raise MalformedTree(f"{node_count} nodes is over the {protocol.MAX_TREE_NODES}-node bound")
    if (root_id == 0) != (node_count == 0):
        raise MalformedTree(
            f"root is {root_id} with {node_count} nodes: root is 0 if and only if the tree is empty"
        )

    nodes: dict[int, Node] = {}
    pos = _HEADER.size
    previous_id = 0
    for index in range(node_count):
        if size - pos < 4:
            raise MalformedTree(f"record {index} of {node_count} is missing: the payload ended")
        record_len = _U32.unpack_from(data, pos)[0]
        pos += 4
        if record_len > size - pos:
            raise MalformedTree(f"record {index}'s record_len {record_len} runs past the payload")
        node = _decode_record(_Reader(data, pos, pos + record_len), index, accept_synthetic)
        pos += record_len
        if node.id <= previous_id:
            raise MalformedTree(
                f"record {index} has id {node.id} after {previous_id}: ids are nonzero "
                "and strictly ascending"
            )
        previous_id = node.id
        nodes[node.id] = node
    if pos != size:
        raise MalformedTree(
            f"{size - pos} bytes follow the last record: the header does not account for them"
        )

    return _link(nodes, root_id, accept_synthetic)


def _decode_record(reader: _Reader, index: int, accept_synthetic: bool) -> Node:
    node_id, role_value, record_flags, x, y, width, height = reader.fixed()
    where = f"record {index} (id {node_id})"
    if node_id == 0:
        raise MalformedTree(f"record {index} has id 0: ids are nonzero")
    try:
        role = NodeRole(role_value)
    except ValueError:
        raise MalformedTree(f"{where} has role {role_value}, which is not a node_role") from None
    if record_flags & ~_HAS_BOUNDS:
        raise MalformedTree(
            f"{where} sets reserved record_flags bits {record_flags & ~_HAS_BOUNDS:#x}"
        )
    if record_flags & _HAS_BOUNDS:
        bounds: Bounds | None = Bounds(x, y, width, height)
    else:
        if x or y or width or height:
            raise MalformedTree(f"{where} has no bounds but nonzero x, y, width or height")
        bounds = None

    state_count = reader.u32(f"{where}'s state_count")
    if state_count > protocol.MAX_NODE_STATES:
        raise MalformedTree(
            f"{where} has {state_count} states, over the {protocol.MAX_NODE_STATES} bound"
        )
    states: list[NodeState] = []
    for _ in range(state_count):
        value = reader.u32(f"{where}'s states")
        if states and value <= states[-1]:
            raise MalformedTree(f"{where}'s states are not strictly ascending")
        try:
            states.append(NodeState(value))
        except ValueError:
            raise MalformedTree(
                f"{where} has state {value:#x}, which is not a node_state"
            ) from None
    if NodeState.SYNTHETIC in states and not accept_synthetic:
        raise MalformedTree(
            f"{where} is a synthetic node and this observer did not accept synthetic nodes"
        )

    child_count = reader.u32(f"{where}'s child_count")
    if child_count * 4 > reader.remaining:
        raise MalformedTree(f"{where}'s {child_count} children run past the end of its record")
    children = tuple(reader.u32(f"{where}'s children") for _ in range(child_count))

    property_count = reader.u32(f"{where}'s property_count")
    if property_count > protocol.MAX_NODE_PROPERTIES:
        raise MalformedTree(
            f"{where} has {property_count} properties, "
            f"over the {protocol.MAX_NODE_PROPERTIES} bound"
        )
    strings: dict[str, str] = {}
    confidence: int | None = None
    previous_property = -1
    for _ in range(property_count):
        property_id = reader.u32(f"{where}'s property id")
        if property_id <= previous_property:
            raise MalformedTree(f"{where}'s property ids are not strictly ascending")
        previous_property = property_id
        length = reader.u32(f"{where}'s property length")
        raw = reader.take(length, f"{where}'s property {property_id:#x}")
        if property_id in _STRING_PROPERTIES:
            strings[_STRING_PROPERTIES[NodeProperty(property_id)]] = _decode_string(
                raw, f"{where}'s {_STRING_PROPERTIES[NodeProperty(property_id)]}"
            )
        elif property_id == NodeProperty.CONFIDENCE:
            if length != 1:
                raise MalformedTree(f"{where}'s confidence is {length} bytes, not 1")
            confidence = raw[0]
        # Any other id is skipped: the page lets the property set grow.

    if reader.remaining:
        raise MalformedTree(
            f"{where}'s record_len leaves {reader.remaining} bytes its fields do not take"
        )
    return Node(
        id=node_id,
        role=role,
        states=frozenset(states),
        bounds=bounds,
        children=children,
        confidence=confidence,
        **strings,
    )


def _decode_string(raw: memoryview, what: str) -> str:
    if len(raw) > protocol.MAX_NODE_STRING_BYTES:
        raise MalformedTree(
            f"{what} is {len(raw)} bytes, over the {protocol.MAX_NODE_STRING_BYTES}-byte bound"
        )
    data = bytes(raw)
    if b"\x00" in data:
        raise MalformedTree(f"{what} contains a NUL byte")
    try:
        return data.decode("utf-8", errors="strict")
    except UnicodeDecodeError:
        raise MalformedTree(f"{what} is not valid UTF-8") from None


def _link(nodes: dict[int, Node], root_id: int, accept_synthetic: bool) -> Tree:
    """Check rules 3 and 4 (one tree, no cycle, all reachable) and order it."""
    if not nodes:
        return Tree(nodes={}, order=(), parents={}, root=None, accept_synthetic=accept_synthetic)
    if root_id not in nodes:
        raise MalformedTree(f"root {root_id} is not the id of a record")
    parents: dict[int, int] = {}
    for node in nodes.values():
        for child in node.children:
            if child not in nodes:
                raise MalformedTree(
                    f"node {node.id} lists child {child}, which is not the id of a record"
                )
            if child == root_id:
                raise MalformedTree(f"the root {root_id} appears in node {node.id}'s child list")
            if child in parents:
                raise MalformedTree(
                    f"node {child} appears in more than one child list "
                    f"(under {parents[child]} and {node.id})"
                )
            parents[child] = node.id
    # Every non-root node has exactly one parent now. What that does not rule
    # out is a cycle detached from the root (2 -> 3 -> 2): walk from the root,
    # iteratively so a deep tree cannot exhaust Python's recursion limit, and
    # require that the walk reaches every node.
    order: list[Node] = []
    stack = [root_id]
    while stack:
        node = nodes[stack.pop()]
        order.append(node)
        stack.extend(reversed(node.children))
    if len(order) != len(nodes):
        raise MalformedTree(
            f"{len(nodes) - len(order)} nodes are not reachable from the root: "
            "the records do not form one tree"
        )
    return Tree(
        nodes=nodes,
        order=tuple(order),
        parents=parents,
        root=nodes[root_id],
        accept_synthetic=accept_synthetic,
    )
