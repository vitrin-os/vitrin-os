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

**A tree may not hold every row.** Most toolkits make nodes only for the rows
they have drawn, and a shim stops at a bound of its own. ``Node.rows`` says of a
list how many of its rows are here, out of how many, and whether that is all of
them; ``Tree.partial`` holds every node known to lack some. A lookup that finds
nothing in such a tree says so: it warns with
:class:`~vitrin_os.errors.PartialSearch`, which names the lists.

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

import enum
import struct
import warnings
from collections.abc import Iterator, Mapping
from dataclasses import dataclass, replace
from types import MappingProxyType

from . import protocol
from .errors import AmbiguousMatch, MalformedTree, NodeInvalidated, PartialSearch
from .protocol import NodeProperty, NodeRole, NodeState

__all__ = [
    "Bounds",
    "Completeness",
    "Node",
    "NodeRef",
    "RowsInTree",
    "Tree",
    "TreeCache",
    "decode_tree",
]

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
# The properties that are one u32.
_COUNT_PROPERTIES = {
    NodeProperty.POSITION_IN_SET: "position_in_set",
    NodeProperty.SIZE_OF_SET: "size_of_set",
    NodeProperty.ROW_COUNT: "row_count",
    NodeProperty.CHILDREN_OMITTED: "children_omitted",
}
# The page's "Rows that are not in the tree": what a row is, and what a list.
_ROWS = frozenset({NodeRole.ROW, NodeRole.LIST_ITEM, NodeRole.LIST_BOX_OPTION, NodeRole.TREE_ITEM})
_TABLES = frozenset({NodeRole.TABLE, NodeRole.GRID, NodeRole.TREE_GRID})
_LISTS = _TABLES | {NodeRole.LIST, NodeRole.LIST_BOX, NodeRole.TREE}
_CELLS = frozenset({NodeRole.CELL, NodeRole.GRID_CELL})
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


class Completeness(enum.StrEnum):
    """Whether a tree holds every row of a list."""

    #: The app says how many rows there are, and they are all here.
    COMPLETE = "complete"
    #: Rows are missing: the app says there are more, or the shim left some out.
    PARTIAL = "partial"
    #: Nothing says. Never to be taken for complete.
    UNKNOWN = "unknown"


@dataclass(frozen=True, slots=True)
class RowsInTree:
    """How many of a list's rows the tree holds. ``str()`` is ``"20 of 500"``.

    ``present`` counts the list's own rows that are in the tree, not the rows
    under a row of a tree. ``total`` is how many the app says there are, or
    ``None`` when it does not say.
    """

    present: int
    total: int | None
    state: Completeness

    def __str__(self) -> str:
        return f"{self.present} of {'unknown' if self.total is None else self.total}"


@dataclass(frozen=True, slots=True)
class Node:
    """One node of a semantic tree, as its record carried it.

    ``id`` is unique within one payload. Across payloads it is the core's
    identity (E2.2): the same id in two trees is the same element, and an id
    is never reissued (P2.2.1). :class:`NodeRef` also refuses a held id
    whose role changed, a check the SDK can make on its own and that a core
    keeping that promise never trips. ``name``,
    ``description`` and ``value`` are ``None`` when the record has no such
    property, which is not the same as an empty string. ``confidence`` is
    the reserved E2.4 byte, present only on a synthetic node's record.

    ``rows`` says whether a list's children are all of its rows
    (:class:`RowsInTree`). It is there for a list, list box, tree, table, grid
    or tree grid, and for a row that has rows of its own; ``None`` for any other
    node. ``position_in_set`` is a row's place among all the rows of its list,
    from 0, drawn or not. ``size_of_set`` and ``row_count`` are the totals as
    the record carried them, and ``children_omitted`` how many of the node's
    children the shim left out, 0 when none.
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
    position_in_set: int | None = None
    size_of_set: int | None = None
    row_count: int | None = None
    children_omitted: int = 0
    rows: RowsInTree | None = None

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

    __slots__ = ("_nodes", "_order", "_parents", "_partial", "_root", "accept_synthetic")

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
        self._partial = tuple(
            node
            for node in order
            if node.children_omitted
            or (node.rows is not None and node.rows.state is Completeness.PARTIAL)
        )
        #: Whether this tree was decoded for an observer that accepts
        #: synthetic nodes. Without it no node of this tree is synthetic.
        self.accept_synthetic = accept_synthetic

    @property
    def root(self) -> Node | None:
        """The root node, or ``None`` for the empty tree."""
        return self._root

    @property
    def partial(self) -> tuple[Node, ...]:
        """The nodes known to lack rows or children, in document order.

        Not empty means that the tree does not hold all of the app's interface:
        a list drew only some of its rows, or the shim cut the tree at a bound
        of its own. Empty does not mean that it does. A list of which nothing
        says how many rows it has is not here: its ``rows.state`` is
        ``unknown``.
        """
        return self._partial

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
        nothing is not a lookup. No match is an empty list, with a
        :class:`~vitrin_os.errors.PartialSearch` warning when the tree is known
        to lack some of the app's rows (:attr:`partial`).
        """
        return self._matches(role, name, 0)

    def _matches(self, role: NodeRole | str | None, name: str | None, nth: int) -> list[Node]:
        """Every match, and a warning when there are not more than ``nth`` and
        the tree is partial. Called by the public lookups alone: the warning
        points at their caller."""
        wanted_role = _resolve_role(role) if role is not None else None
        if wanted_role is None and name is None:
            raise TypeError("find needs a role, a name, or both")
        if name is not None and not isinstance(name, str):
            raise TypeError(f"name must be a str, not {type(name).__name__}")
        matches = [
            node
            for node in self._order
            if (wanted_role is None or node.role == wanted_role)
            and (name is None or node.name == name)
        ]
        if len(matches) <= nth and self._partial:
            warnings.warn(
                PartialSearch(
                    f"nothing matches {_describe(role, name)}, and the tree does not hold all of "
                    + ", ".join(_lacking(node) for node in self._partial[:8])
                    + (", ..." if len(self._partial) > 8 else ""),
                    self._partial,
                ),
                stacklevel=3,
            )
        return matches

    def find(
        self,
        role: NodeRole | str | None = None,
        name: str | None = None,
        *,
        nth: int | None = None,
    ) -> Node | None:
        """The one node matching ``role`` and ``name``, or ``None``.

        Matching is exactly :meth:`find_all`'s. Then:

        * no match returns ``None``, with a
          :class:`~vitrin_os.errors.PartialSearch` warning that names the lists
          known to lack rows, if there are any (:attr:`partial`);
        * one match returns it;
        * more than one raises :class:`~vitrin_os.errors.AmbiguousMatch`,
          unless ``nth`` is given: ``nth=0`` is the first match in document
          order, ``nth=1`` the second, and an ``nth`` past the last match
          returns ``None``, like any other lookup that finds nothing.
        """
        if nth is not None and (isinstance(nth, bool) or not isinstance(nth, int) or nth < 0):
            raise ValueError(f"nth must be a non-negative int, not {nth!r}")
        matches = self._matches(role, name, nth or 0)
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


def _lacking(node: Node) -> str:
    """``node`` and what of it is missing, for a message. A name is the app's,
    of up to 4096 bytes, and Python keeps the text of a warning it has shown."""
    if node.name is not None and len(node.name) > 40:
        node = replace(node, name=node.name[:40] + "...")
    if node.rows is not None:
        return f"{node!r} ({node.rows} rows)"
    return f"{node!r} ({node.children_omitted} children left out)"


class _Reader:
    """Bounds-checked little-endian reads over one byte range."""

    __slots__ = ("_data", "_end", "_pos", "properties")

    def __init__(self, data: memoryview, start: int, end: int) -> None:
        self._data = data
        self._pos = start
        self._end = end
        #: How many properties the record had, the skipped ones included.
        self.properties = 0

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
    properties = 0
    for index in range(node_count):
        if size - pos < 4:
            raise MalformedTree(f"record {index} of {node_count} is missing: the payload ended")
        record_len = _U32.unpack_from(data, pos)[0]
        pos += 4
        if record_len > size - pos:
            raise MalformedTree(f"record {index}'s record_len {record_len} runs past the payload")
        reader = _Reader(data, pos, pos + record_len)
        node = _decode_record(reader, index, accept_synthetic)
        pos += record_len
        properties += reader.properties
        if properties > protocol.MAX_TREE_PROPERTIES:
            raise MalformedTree(
                f"the tree has over {protocol.MAX_TREE_PROPERTIES} properties, its bound"
            )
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
    reader.properties = property_count
    strings: dict[str, str] = {}
    counts: dict[str, int] = {}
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
        elif property_id in _COUNT_PROPERTIES:
            field = _COUNT_PROPERTIES[NodeProperty(property_id)]
            if length != 4:
                raise MalformedTree(f"{where}'s {field} is {length} bytes, not 4")
            counts[field] = _U32.unpack(raw)[0]
            if field == "children_omitted" and not counts[field]:
                raise MalformedTree(f"{where} has a children_omitted of 0")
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
        name=strings.get("name"),
        description=strings.get("description"),
        value=strings.get("value"),
        confidence=confidence,
        position_in_set=counts.get("position_in_set"),
        size_of_set=counts.get("size_of_set"),
        row_count=counts.get("row_count"),
        children_omitted=counts.get("children_omitted", 0),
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
    _count_rows(nodes, order, parents)
    return Tree(
        nodes=nodes,
        order=tuple(order),
        parents=parents,
        root=nodes[root_id],
        accept_synthetic=accept_synthetic,
    )


def _count_rows(nodes: dict[int, Node], order: list[Node], parents: Mapping[int, int]) -> None:
    """Give every list its ``rows``, by the page's "Reading a list".

    A row belongs to the nearest list or row above it, and so does a node that
    is neither, with whatever the shim left out of it.
    """
    owners: dict[int, int] = {}  # a node's id -> the list or row it is, or is under
    present: dict[int, int] = {}
    cut: set[int] = set()
    for node in order:
        above = owners.get(parents.get(node.id, 0), 0)
        is_row = node.role in _ROWS
        if is_row and above:
            present[above] = present.get(above, 0) + 1
        owner = node.id if is_row or node.role in _LISTS else above
        owners[node.id] = owner
        if node.children_omitted and owner:
            cut.add(owner)
    for index, node in enumerate(order):
        here = present.get(node.id, 0)
        total = node.row_count if node.role in _TABLES else node.size_of_set
        if node.role not in _LISTS and (node.role not in _ROWS or not (here or total)):
            continue
        if node.id in cut:
            state = Completeness.PARTIAL
        elif total is None or total < here:
            state = Completeness.UNKNOWN
        elif total == here:
            state = Completeness.COMPLETE
        elif not here and any(nodes[child].role in _CELLS for child in node.children):
            # A table whose cells hang on it with no row between them, as GTK 3
            # gives a tree view: its rows cannot be counted.
            state = Completeness.UNKNOWN
        else:
            state = Completeness.PARTIAL
        counted = replace(node, rows=RowsInTree(here, total, state))
        order[index] = nodes[node.id] = counted


# ---------------------------------------------------------------------------
# Deltas and the incremental cache (P2.2.5)
# ---------------------------------------------------------------------------
#
# Written against docs/protocol/12-semantic-nodes.md, "The delta payload", and
# against nothing in crates/vitrin-protocol (D8, as above). The golden vectors
# under tests/golden/tree_deltas.txt are the reference differ's output, and
# this reader is held to them byte for byte.

_DELTA_HEADER = struct.Struct("<4sIIIII")  # magic, format, base, version, root, op_count
_DELTA_MAGIC = b"VTRD"
_OP_SPLICE, _OP_REMOVE, _OP_INSERT, _OP_PATCH = 1, 2, 3, 4
_PATCH_ROLE, _PATCH_BOUNDS, _PATCH_STATES = 1, 2, 4
_PATCH_FIELDS = _PATCH_ROLE | _PATCH_BOUNDS | _PATCH_STATES
# role, record_flags, x, y, width, height: a record's fixed part after its id.
_BODY_FIXED = struct.Struct("<IIiiII")


@dataclass(slots=True)
class _Raw:
    """One node as its record carries it, every property kept as bytes.

    The form a delta edits and the canonical writer writes. A property id
    this SDK does not know survives an edit untouched, which is what lets the
    reconstructed tree re-encode to the core's bytes exactly.
    """

    role: int
    flags: int
    x: int
    y: int
    width: int
    height: int
    states: tuple[int, ...]
    children: list[int]
    props: dict[int, bytes]

    def copy(self) -> _Raw:
        return _Raw(
            self.role,
            self.flags,
            self.x,
            self.y,
            self.width,
            self.height,
            self.states,
            list(self.children),
            dict(self.props),
        )


def _refuse(why: str) -> MalformedTree:
    return MalformedTree(f"delta refused: {why}")


def _read_states(reader: _Reader, what: str) -> tuple[int, ...]:
    count = reader.u32(f"{what}'s state_count")
    if count > protocol.MAX_NODE_STATES:
        raise _refuse(f"{what} has {count} states, over the {protocol.MAX_NODE_STATES} bound")
    if count * 4 > reader.remaining:
        raise _refuse(f"{what}'s {count} states run past the end of its op")
    return tuple(reader.u32(f"{what}'s states") for _ in range(count))


def _read_props(reader: _Reader, what: str) -> dict[int, bytes]:
    count = reader.u32(f"{what}'s property count")
    if count > protocol.MAX_NODE_PROPERTIES:
        raise _refuse(
            f"{what} has {count} properties, over the {protocol.MAX_NODE_PROPERTIES} bound"
        )
    props: dict[int, bytes] = {}
    previous = -1
    for _ in range(count):
        property_id = reader.u32(f"{what}'s property id")
        if property_id <= previous:
            raise _refuse(f"{what}'s property ids are not strictly ascending")
        previous = property_id
        length = reader.u32(f"{what}'s property length")
        props[property_id] = bytes(reader.take(length, f"{what}'s property {property_id:#x}"))
    return props


def _read_body(reader: _Reader, what: str) -> _Raw:
    """A record's fields from ``role`` to the end of its properties."""
    role, flags, x, y, width, height = _BODY_FIXED.unpack(
        reader.take(_BODY_FIXED.size, f"{what}'s fixed fields")
    )
    states = _read_states(reader, what)
    child_count = reader.u32(f"{what}'s child_count")
    if child_count * 4 > reader.remaining:
        raise _refuse(f"{what}'s {child_count} children run past the end of its op")
    children = [reader.u32(f"{what}'s children") for _ in range(child_count)]
    return _Raw(role, flags, x, y, width, height, states, children, _read_props(reader, what))


def _raw_records(payload: bytes) -> tuple[int, dict[int, _Raw]]:
    """The records of a full tree that :func:`decode_tree` already accepted."""
    data = memoryview(payload)
    _, _, node_count, root = _HEADER.unpack_from(data, 0)
    nodes: dict[int, _Raw] = {}
    pos = _HEADER.size
    for _ in range(node_count):
        record_len = _U32.unpack_from(data, pos)[0]
        reader = _Reader(data, pos + 4, pos + 4 + record_len)
        node_id = reader.u32("a record's id")
        nodes[node_id] = _read_body(reader, f"record {node_id}")
        pos += 4 + record_len
    return root, nodes


def _encode_full(root: int, nodes: Mapping[int, _Raw]) -> bytes:
    """The canonical ``canonical_v1`` encoding: one tree, one byte string."""
    out = bytearray(_HEADER.pack(protocol.TREE_MAGIC, 1, len(nodes), root))
    for node_id in sorted(nodes):
        node = nodes[node_id]
        body = bytearray(
            struct.pack(
                "<IIIiiII",
                node_id,
                node.role,
                node.flags,
                node.x,
                node.y,
                node.width,
                node.height,
            )
        )
        body += _U32.pack(len(node.states))
        for state in node.states:
            body += _U32.pack(state)
        body += _U32.pack(len(node.children))
        for child in node.children:
            body += _U32.pack(child)
        body += _U32.pack(len(node.props))
        for property_id in sorted(node.props):
            value = node.props[property_id]
            body += _U32.pack(property_id) + _U32.pack(len(value)) + value
        out += _U32.pack(len(body)) + body
    return bytes(out)


def _apply_delta(
    root: int, nodes: Mapping[int, _Raw], held_version: int, payload: bytes
) -> tuple[int, dict[int, _Raw], int]:
    """Apply one delta to a copy of the tree held at ``held_version``.

    Returns the result's root, nodes and version. Raises
    :class:`MalformedTree` unless every rule of "What makes a delta
    well-formed" held, and then nothing of the held tree has changed. Rule 8
    (the result is a valid full tree) and the record rules an insert or a
    patch must meet are the caller's, by decoding the result's encoding.
    """
    data = memoryview(bytes(payload))
    size = len(data)
    if size > protocol.MAX_TREE_BYTES:
        raise _refuse(f"{size} bytes is over the {protocol.MAX_TREE_BYTES}-byte bound")
    if size < _DELTA_HEADER.size:
        raise _refuse(f"{size} bytes is shorter than the 24-byte header")
    magic, fmt, base, version, new_root, op_count = _DELTA_HEADER.unpack_from(data, 0)
    # Rule 1: magic and format.
    if magic != _DELTA_MAGIC:
        raise _refuse(f"magic is {bytes(magic)!r}, not {_DELTA_MAGIC!r}")
    if fmt != protocol.TreeFormat.CANONICAL_V1:
        raise _refuse(f"format is {fmt}, not canonical_v1 (1)")
    # Rule 2: bound to the held version.
    if base == 0 or base != held_version:
        raise _refuse(f"base_version is {base}, and this reader holds version {held_version}")
    if version < base or (version == base and op_count):
        raise _refuse(f"version {version} with base {base} and {op_count} ops")

    base_ids = frozenset(nodes)
    work = {node_id: node.copy() for node_id, node in nodes.items()}
    inserted: set[int] = set()
    listed: set[int] | None = None
    last = (0, 0)
    pos = _DELTA_HEADER.size
    for index in range(op_count):
        if size - pos < 4:
            raise _refuse(f"op {index} of {op_count} is missing: the payload ended")
        op_len = _U32.unpack_from(data, pos)[0]
        end = pos + 4 + op_len
        if end > size:
            raise _refuse(f"op {index}'s op_len {op_len} runs past the payload")
        reader = _Reader(data, pos + 4, end)
        kind = reader.u32(f"op {index}'s kind")
        if kind not in (_OP_SPLICE, _OP_REMOVE, _OP_INSERT, _OP_PATCH):
            # Rule 1: never skipped. Skipping a structural op is a
            # mis-application.
            raise _refuse(f"op {index} has kind {kind}, which the format does not define")
        key = reader.u32(f"op {index}'s key")
        # Rule 3: canonical order, no key 0.
        if key == 0 or (kind, key) <= last:
            raise _refuse(f"op {index} ({kind}, {key}) is out of canonical order")
        last = (kind, key)
        where = f"op {index} on {key}"

        if kind == _OP_SPLICE:
            at = reader.u32(f"{where}'s index")
            delete = reader.u32(f"{where}'s delete_count")
            insert_count = reader.u32(f"{where}'s insert_count")
            if insert_count * 4 > reader.remaining:
                raise _refuse(f"{where}'s {insert_count} ids run past the end of its op")
            ids = [reader.u32(f"{where}'s ids") for _ in range(insert_count)]
            # Rule 4.
            if key not in base_ids or key not in work:
                raise _refuse(f"{where} splices a node the base tree does not have")
            children = work[key].children
            if at + delete > len(children) or (delete == 0 and not ids) or 0 in ids:
                raise _refuse(f"{where} is past the end of its list, empty, or inserts id 0")
            children[at : at + delete] = ids
        elif kind == _OP_REMOVE:
            # Rule 5: present, and no present node's child. The ids the lists
            # name once the splices are done: a node an earlier remove took
            # with its subtree is absent, so a list it named needs no update.
            if listed is None:
                listed = {c for n in work.values() for c in n.children}
            if key not in work or key in listed:
                raise _refuse(f"{where} removes a node that is absent or still attached")
            # The whole subtree, through the lists as the splices left them:
            # a node spliced out of it first survives, and one attached
            # elsewhere but never detached goes, leaving its new parent naming
            # nothing (rule 8 refuses that below).
            stack = [key]
            while stack:
                gone = work.pop(stack.pop(), None)
                if gone is not None:
                    stack.extend(gone.children)
        elif kind == _OP_INSERT:
            node = _read_body(reader, where)
            # Rule 6: never a base id, not even one this delta removed.
            if key in base_ids:
                raise _refuse(f"{where} inserts an id the base tree has: ids are never reused")
            work[key] = node
            inserted.add(key)
        else:  # _OP_PATCH
            fields = reader.u32(f"{where}'s fields")
            # Rule 7.
            if key not in base_ids or key not in work or key in inserted:
                raise _refuse(f"{where} patches a node that is not a present base node")
            if fields & ~_PATCH_FIELDS:
                raise _refuse(f"{where} sets reserved fields bits {fields & ~_PATCH_FIELDS:#x}")
            node = work[key]
            if fields & _PATCH_ROLE:
                node.role = reader.u32(f"{where}'s role")
            if fields & _PATCH_BOUNDS:
                node.flags, node.x, node.y, node.width, node.height = struct.unpack(
                    "<IiiII", reader.take(20, f"{where}'s bounds")
                )
            if fields & _PATCH_STATES:
                node.states = _read_states(reader, where)
            sets = _read_props(reader, where)
            unset_count = reader.u32(f"{where}'s unset_count")
            if unset_count * 4 > reader.remaining:
                raise _refuse(f"{where}'s {unset_count} unsets run past the end of its op")
            unsets = [reader.u32(f"{where}'s unsets") for _ in range(unset_count)]
            if any(b <= a for a, b in zip(unsets, unsets[1:])):
                raise _refuse(f"{where}'s unset ids are not strictly ascending")
            if not fields and not sets and not unsets:
                raise _refuse(f"{where} changes nothing")
            if set(sets) & set(unsets):
                raise _refuse(f"{where} sets and unsets one property")
            if any(p not in node.props for p in unsets):
                raise _refuse(f"{where} unsets a property the node does not have")
            node.props.update(sets)
            for property_id in unsets:
                del node.props[property_id]
        if reader.remaining:
            raise _refuse(
                f"op {index}'s op_len leaves {reader.remaining} bytes its fields do not take"
            )
        pos = end
    if pos != size:
        raise _refuse(f"{size - pos} bytes follow the last op")
    return new_root, work, version


class TreeCache:
    """One view object's tree across observations (P2.2.5).

    It holds the version it was last served and the tree at that version,
    and asks the core for the change since: ``since_version`` is the held
    version, and the reply is a delta it applies or a full tree it takes
    whole. The tree it exposes is always the one it would have been served
    whole: a delta's result is checked by re-encoding it and reading it with
    :func:`decode_tree`, so every rule of a full tree holds of it too.

    A delta that breaks a rule is refused **whole** and the held tree stays
    as it was; the caller then resyncs with ``since_version`` 0
    (docs/protocol/12-semantic-nodes.md: "a refused delta costs the reader
    one more round trip").
    """

    __slots__ = ("_accept_synthetic", "_nodes", "_root", "_tree", "_version")

    def __init__(self) -> None:
        self.reset()

    def reset(self) -> None:
        """Drop the held tree: the next observation asks for a full tree."""
        self._version = 0
        self._root = 0
        self._nodes: dict[int, _Raw] = {}
        self._tree = Tree(nodes={}, order=(), parents={}, root=None, accept_synthetic=False)
        self._accept_synthetic = False

    @property
    def version(self) -> int:
        """The version held, ``0`` for none (or the empty tree at version 0)."""
        return self._version

    @property
    def tree(self) -> Tree:
        """The tree held at :attr:`version`."""
        return self._tree

    @property
    def accept_synthetic(self) -> bool:
        """Whether the held tree was read by an observer that accepts
        synthetic nodes."""
        return self._accept_synthetic

    def since_version(self, *, accept_synthetic: bool) -> int:
        """What to ask with: the held version, or ``0`` when no tree is held
        or it was decoded for the other ``accept_synthetic`` (a tree read
        without synthetic nodes is no base for one that may carry them)."""
        return self._version if accept_synthetic == self._accept_synthetic else 0

    def take_full(self, payload: bytes, version: int, *, accept_synthetic: bool) -> Tree:
        """Hold a full tree served at ``version``. A payload that is not
        well-formed raises :class:`MalformedTree` and changes nothing."""
        tree = decode_tree(payload, accept_synthetic=accept_synthetic)
        root, nodes = _raw_records(payload)
        self._commit(root, nodes, tree, version, accept_synthetic)
        return tree

    def take_delta(self, payload: bytes, version: int, *, accept_synthetic: bool) -> Tree:
        """Apply a delta whose result is served at ``version``. A delta that
        breaks a rule raises :class:`MalformedTree` and changes nothing."""
        if self._version == 0:
            raise _refuse("this reader holds no tree to apply it to")
        if accept_synthetic != self._accept_synthetic:
            raise _refuse("the held tree was read for the other accept_synthetic")
        root, nodes, result_version = _apply_delta(self._root, self._nodes, self._version, payload)
        if result_version != version:
            raise _refuse(f"its version {result_version} is not tree_ready's {version}")
        try:
            tree = decode_tree(_encode_full(root, nodes), accept_synthetic=accept_synthetic)
        except MalformedTree as err:
            raise _refuse(f"the result is not a valid tree: {err}") from None
        self._commit(root, nodes, tree, version, accept_synthetic)
        return tree

    def canonical(self) -> bytes:
        """The held tree's canonical encoding: what a full tree at
        :attr:`version` would carry, byte for byte."""
        return _encode_full(self._root, self._nodes)

    def ref(self, node: Node) -> NodeRef:
        """A held reference to ``node`` that follows this cache: see
        :class:`NodeRef`."""
        return NodeRef(self, node)

    def _commit(
        self,
        root: int,
        nodes: dict[int, _Raw],
        tree: Tree,
        version: int,
        accept_synthetic: bool,
    ) -> None:
        self._root, self._nodes, self._tree = root, nodes, tree
        self._version, self._accept_synthetic = version, accept_synthetic


class NodeRef:
    """A node an agent holds across observations, by its core id.

    **It resolves, or it raises; it never re-binds.** :meth:`resolve` returns
    the node with this id in the newest tree the view's cache holds, with its
    current geometry, states and text. A node whose element was removed is no
    longer there, and every use raises
    :class:`~vitrin_os.errors.NodeInvalidated`. An SDK that quietly answered
    with whatever now sits where the node was would make the failure the
    stable-addressing criterion forbids invisible to every test that only
    checks that a call succeeded.

    What makes "the same id" mean "the same element" is the core: ids are its
    identities, and an id it has issued is never issued again within the
    session (docs/protocol/12-semantic-nodes.md, "Ids are the core's"). An id
    never changes role under that rule either, so a held id that now names a
    node of another role is treated as invalidated too, the one re-binding a
    reader can see for itself.
    """

    __slots__ = ("_cache", "id", "role")

    def __init__(self, cache: TreeCache, node: Node) -> None:
        self._cache = cache
        #: The node's core id.
        self.id = node.id
        #: The role it had when it was taken.
        self.role = node.role

    def resolve(self) -> Node:
        """The node now, or :class:`~vitrin_os.errors.NodeInvalidated`."""
        cache = self._cache
        node = cache.tree.nodes.get(self.id)
        if node is None:
            raise NodeInvalidated(
                f"node {self.id} ({self.role.name.lower()}) is not in the view's tree at "
                f"version {cache.version}: its element is gone, and no other node stands in for it",
                node_id=self.id,
                version=cache.version,
            )
        if node.role != self.role:
            raise NodeInvalidated(
                f"node {self.id} was a {self.role.name.lower()} and is now a "
                f"{node.role.name.lower()} at version {cache.version}: an id never changes role, "
                "so this is not the element it named",
                node_id=self.id,
                version=cache.version,
            )
        return node

    @property
    def node(self) -> Node:
        """:meth:`resolve`, as an attribute."""
        return self.resolve()

    @property
    def bounds(self) -> Bounds | None:
        """The node's geometry now (buffer coordinates, as :class:`Bounds`)."""
        return self.resolve().bounds

    def __repr__(self) -> str:
        return f"<NodeRef {self.id} {self.role.name.lower()}>"
