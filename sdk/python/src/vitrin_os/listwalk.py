# SPDX-License-Identifier: Apache-2.0
"""Reading a list whose rows are not all in the tree: ``Grant.rows`` and
``Grant.find_row`` (P2.2.11).

A virtualized list has nodes only for the rows near the view, so no paging of
the tree returns the others. When the rows asked for are in the tree they are
taken from it. When they are not, ``Grant.rows`` asks the app for them, and an
app that can be asked hands them over with nothing moved on screen (P2.5.7).

Otherwise this module turns the wheel over the list, one step at a time, and
joins what each step shows to what it has: ordinary ``move`` and ``scroll``
requests, each checked and recorded as what it is. The rest of this text is
about that.

**A window** is the rows one tree holds of the list. It is read once it has
stood still, and only if it makes sense: toolkits update a row's text, its
place and its rectangle at different moments, and a window caught in between
can stand still for a while with one row's text at another row's place.

**Two windows are joined by the rows they share.** A list whose rows give
their place (``position_in_set``) says itself where a window belongs, and a
place that was read before must still show the same row. In one that gives none
the texts of the shared rows decide, all of them, and there must be one way
only in which they fit. A window that fits nowhere means rows were passed: the
walk goes back and takes smaller steps.

**Where a list ends** is its total, when the app gives one. Without a total it
is where the wheel, turned in several places and waited for each time, moves
nothing, and the last row stands whole at the edge with no room for another. A
wheel that moves nothing while rows are known to be missing is no end: the
list, or its tree, does not follow, and the result says so.

**The person comes first.** The core refuses an act for half a second after a
hand was on the realm's input. A step takes longer than that, so between two
wheel turns the pointer is also put where it already is, often enough to see a
short touch. That takes some three uses a second, and a tree that is read in
less than half a second. With less, a touch can come and go between two acts:
the core refuses what is sent during it, and the walk does not learn of it.
"""

from __future__ import annotations

import bisect
import enum
import itertools
import math
import time
from collections.abc import Callable
from dataclasses import dataclass, field, replace
from functools import partial
from typing import TYPE_CHECKING, TypeVar

from .actions import reveal
from .errors import NodeInvalidated, Preempted, RateLimited, StaleEpoch
from .protocol import (
    MAX_ROW_END,
    MAX_ROWS_PER_REQUEST,
    MAX_TREE_BYTES,
    MAX_TREE_NODES,
    Axis,
    NodeRole,
    NodeState,
    Verb,
)
from .tree import _ROWS, _TABLES, Bounds, Completeness, Node, Tree
from .viewport import (
    _CLIPS,
    _DEAD_STEPS,
    _NOTCH,
    _POLL_S,
    _SLACK,
    _STEADY_S,
    _STILL_S,
    _RANGES,
    _TEXT_TARGETS,
    _above,
    _cut,
    _is_run,
    _region,
    _spots,
    _view,
    patiently,
)

if TYPE_CHECKING:
    from .client import Grant, TreeObservation

_T = TypeVar("_T")

#: How long a window that does not fit what was read is given to come right,
#: and how long one may go on changing or making no sense.
_DOUBT_S = 1.5
_SETTLE_S = 5.0
#: At most this long between two acts, so that a hand on the realm's input is
#: seen: the core holds an act off for 500 ms after one.
_HAND_S = 0.45
#: Firefox gives the wheel turns that follow each other within 1.5 s to the
#: element the first one went to, also when that one could not scroll.
_FORGET_S = 1.6
#: What an app is given to notice where the pointer is, before the first turn.
_ARRIVE_S = 0.3
#: Rows two windows must share, where that many are shown.
_SHARED = 3
#: How often a window that fits nowhere is gone back for.
_LOST = 3
#: The most wheel in one event, and events in one go, over a long way.
_JUMP = 1000 * _NOTCH
_BURST = 20
#: What putting the list back may take, if that is more than what came before
#: it took.
_BACK_S = 15.0


#: Where among the rows the wheel is turned, one spot after the other while it
#: moves nothing. A web list's rows reach past the box they are seen in, and
#: the tree does not say where that ends: at the top of the list the box is
#: around the first of them, at its end around the last, and else the middle.
_AMONG_ROWS = (
    (0.5, 0.5),
    (0.25, 0.3),
    (0.75, 0.7),
    (0.25, 0.5),
    (0.75, 0.5),
    (0.5, 0.3),
    (0.5, 0.7),
    (0.08, 0.5),
    (0.92, 0.5),
)


class Stopped(enum.StrEnum):
    """Why a read of a list ended before it had the rows asked for."""

    #: The grant has no ``actuate_pointer``, so only the tree was read.
    NO_POINTER = "no_pointer"
    #: A person used the realm's input. Nothing was sent after that, also
    #: when all the rows had been read and the list was on its way back.
    PHYSICAL_INPUT = "physical_input"
    #: The call's timeout, or a rate budget too small for it.
    TIMEOUT = "timeout"
    #: The rows in the tree do not follow the list: the wheel moved none of
    #: them, and nothing shows that there are no others, or it left them where
    #: no list has rows.
    NOT_FOLLOWED = "not_followed"
    #: Two windows could not be joined with nothing left out between them.
    NOT_JOINED = "not_joined"
    #: A place showed another row than it did before.
    CHANGED = "changed"
    #: The app handed over as much as one read holds. ``next`` goes on.
    FULL = "full"
    #: No part of the list is in view, so there is nowhere to turn the wheel.
    #: Reveal one of its rows first.
    OUT_OF_VIEW = "out_of_view"
    #: The list is no longer in the tree.
    GONE = "gone"


@dataclass(frozen=True, slots=True)
class Row:
    """One row of a list, as it was read.

    ``index`` is its place among all the rows of the list, from 0, or ``None``
    when neither the app nor the walk could tell. ``text`` is the row's name,
    or, when it has none, what is written in it, one after the other. ``nodes`` are the row and
    everything in it, in document order, ``node`` the row itself.

    ``epoch`` is the version of the tree they were read in: the epoch to act on
    any of them at. A row that has been scrolled away since is answered
    ``stale``, also when the app draws another row into the same widgets. For a
    row that is not ``drawn`` it is the version the view had when the app
    answered.
    """

    index: int | None
    text: str
    node: Node
    epoch: int
    nodes: tuple[Node, ...] = field(repr=False)
    #: What each node in it says, for a match.
    said: tuple[str, ...] = field(repr=False, compare=False)
    #: Whether the app had drawn it. ``False`` for a row the app handed over
    #: when it was asked: its nodes have no bounds and their ids name no node of
    #: the view, so it is there to be read and cannot be acted on. Bring it on
    #: screen first, and act on the node it then has.
    drawn: bool = True


@dataclass(frozen=True, slots=True)
class Gap:
    """Rows that were asked for and not read: from ``first`` up to ``end``,
    which is not one of them.

    ``end`` is ``None`` when nothing says how far the list goes, and ``first``
    when nothing says where the rows that were read belong.
    """

    first: int | None
    end: int | None


@dataclass(frozen=True, slots=True)
class ListRows:
    """What :meth:`~vitrin_os.client.Grant.rows` read.

    ``state`` is about the **list**, not the page that was asked for:

    * ``complete``: ``rows`` is every row, and the app's own total says so.
    * ``unknown``: the list was read from one end to the other with nothing
      left out, and the app gives no total to hold that against.
    * ``partial``: the list has, or may have, rows that are not in ``rows``.

    ``missing`` names the rows that were asked for and not read, and is empty
    when the page is whole. ``next`` is the ``first`` to go on with, ``None``
    when there is nothing after this page. ``stopped`` says why a read ended
    early, and a loop over the pages has to end there too: ``next`` is then the
    first row that is missing, and can be the ``first`` that was asked for.
    ``put_back`` is whether the list is known to stand where it stood before
    the call.

    When nothing says where the rows that were read belong, their ``index`` is
    ``None``, ``missing`` is one :class:`Gap` with no ``first`` and no ``end``,
    ``next`` is ``None``, and ``rows`` are the first ``count`` of those that
    were read, wherever ``first`` is.
    """

    rows: tuple[Row, ...]
    state: Completeness
    total: int | None
    missing: tuple[Gap, ...]
    next: int | None
    stopped: Stopped | None
    put_back: bool


@dataclass(frozen=True, slots=True)
class FoundRow:
    """What :meth:`~vitrin_os.client.Grant.find_row` found.

    ``row`` is the match, or ``None``. ``read`` is everything that was read on
    the way. No match in a list that was not read whole does not mean that the
    row is not there: only ``read.state`` ``complete`` does.

    With ``put_back=False``, a match and a ``read.stopped`` mean that the row
    was found and could not be brought to where a click is sure to land on it,
    or that a person took over.
    """

    row: Row | None
    read: ListRows


# ---------------------------------------------------------------------------
# A window.
# ---------------------------------------------------------------------------


@dataclass(slots=True)
class _Cell:
    """A row in one window."""

    node: Node
    #: What it says (:func:`_said`), and every name and value in it.
    says: tuple[str, ...]
    full: tuple[str, ...]
    place: int | None

    @property
    def box(self) -> Bounds:
        assert self.node.bounds is not None
        return self.node.bounds

    @property
    def bottom(self) -> int:
        return self.box.y + self.box.height


@dataclass(slots=True)
class _Window:
    """The rows one tree holds of the list, in order."""

    tree: Tree
    epoch: int
    listed: Node
    cells: list[_Cell]
    #: Those that stand together, which is what is joined.
    run: list[_Cell]
    #: Whether the run makes sense: every row has a rectangle, and they stand
    #: one after the other in the order of their places.
    sound: bool
    #: The place of the run's first row, once it is known.
    lo: int = 0

    @property
    def hi(self) -> int:
        return self.lo + len(self.run) - 1

    def key(self) -> tuple[object, ...]:
        return tuple((c.node.id, c.says, c.full, c.place, c.node.bounds) for c in self.cells)

    def moving(self) -> bool:
        return any(NodeState.IN_TRANSITION in cell.node.states for cell in self.run)

    def lacks(self, place: int) -> bool:
        """Whether the rows around ``place`` are here and that one is not."""
        places = [cell.place for cell in self.cells if cell.place is not None]
        above = max((at for at in places if at <= place), default=None)
        below = min((at for at in places if at >= place), default=None)
        return above is not None and below is not None and 1 < below - above <= len(places)

    def pitch(self) -> float:
        """How far one row is from the next."""
        first, last = self.run[0].box, self.run[-1].box
        if len(self.run) > 1 and last.y > first.y:
            return (last.y - first.y) / (len(self.run) - 1)
        return max(first.height, 1)


def _rows_of(tree: Tree, listed: Node) -> list[Node]:
    """The list's own rows in document order: those with no other list or row
    between, the rule ``Node.rows`` is counted by."""
    rows: list[Node] = []
    waiting = list(reversed(tree.children(listed)))
    while waiting:
        node = waiting.pop()
        if node.role in _ROWS:
            rows.append(node)
        elif node.rows is None:
            waiting.extend(reversed(tree.children(node)))
    return rows


def _said(tree: Tree, node: Node) -> tuple[str, ...]:
    """What a node says: its name, or its text when it has none, and both for a
    widget that holds a value. A name wins over a text because a GTK 4 label
    drawn again for another row was seen with the new name and the old text."""
    text = tree._text(node)[0]
    if node.role in _TEXT_TARGETS or node.role in _RANGES:
        return tuple(said for said in (node.name, text) if said)
    said = node.name or text
    return (said,) if said else ()


def _written(tree: Tree, row: Node, below: list[Node]) -> tuple[str, ...]:
    """What is written in a row without a name. What a node says is not said
    again for what is in it, as the label of a button. Two cells that say the
    same are both said."""
    written: list[str] = []
    said: dict[int, tuple[str, ...]] = {}
    for node in (row, *below):
        parent = tree.parent(node) if node is not row else None
        above = said.get(parent.id, ()) if parent else ()
        own = tuple(text for text in dict.fromkeys(_said(tree, node)) if text not in above)
        written += own
        said[node.id] = above + own
    return tuple(written)


def _cell(tree: Tree, row: Node) -> _Cell:
    below = [node for node in tree._below(row) if not _is_run(node)]
    says = (row.name,) if row.name else _written(tree, row, below)
    full = [text for at in (row, *below) for text in (at.name, tree._text(at)[0]) if text]
    return _Cell(row, says, tuple(full), row.position_in_set)


def _row(tree: Tree, epoch: int, cell: _Cell, index: int | None, drawn: bool = True) -> Row:
    nodes = (cell.node, *tree._below(cell.node))
    return Row(
        index=index,
        text=" ".join(cell.says),
        node=cell.node,
        epoch=epoch,
        nodes=nodes,
        said=tuple(said for node in nodes for said in _said(tree, node)),
        drawn=drawn,
    )


def _alike(one: Row, other: Row) -> bool:
    """Whether two readings can be of one row. An app may say more of a row it
    draws than of one it hands over, or less."""
    a, b = set(one.said), set(other.said)
    return one.text == other.text or a <= b or b <= a


def _follows(above: _Cell, below: _Cell) -> bool:
    """Whether ``below`` stands after ``above``: under it, or beside it."""
    a, b = above.box, below.box
    give = min(a.height, b.height) // 2
    if b.y >= a.y + a.height - give:
        return True
    return abs(a.y - b.y) <= give and (b.x >= a.x + a.width or a.x >= b.x + b.width)


def _least(cells: list[_Cell]) -> int:
    """The height of the lowest row. The first and the last may be cut off by
    the edge of the list."""
    return min((cell.box.height for cell in cells[1:-1] or cells), default=1)


def _others(window: _Window) -> tuple[list[int], list[int]]:
    """What the list draws that is in no row, as a heading: the upper edges in
    order, and with each the lowest lower edge up to there."""
    inside = {node.id for cell in window.cells for node in window.tree._below(cell.node)}
    inside.update(cell.node.id for cell in window.cells)
    boxes = sorted(
        (node.bounds.y, node.bounds.y + node.bounds.height)
        for node in window.tree._below(window.listed)
        if node.id not in inside and not node.children and node.bounds
    )
    lowest = list(itertools.accumulate((end for _, end in boxes), max))
    return [top for top, _ in boxes], lowest


def _apart(others: tuple[list[int], list[int]], above: _Cell, below: _Cell, room: int) -> bool:
    """Whether there is ``room`` for a row between the two, with nothing drawn
    there: a heading between two rows is no missing row."""
    at, end = above.bottom, below.box.y
    tops, lowest = others
    n = bisect.bisect_right(tops, at)
    while end - at >= room:
        if n:
            at = max(at, lowest[n - 1])
        if n == len(tops) or tops[n] - at >= room:
            break
        n += 1
    return end - at >= room


def _look(
    tree: Tree, epoch: int, listed: Node, placed: bool | None, least: float = math.inf
) -> _Window:
    """The window ``tree`` shows. ``placed`` says whether the rows' own places
    are what counts, ``None`` when that is not decided yet, and ``least`` how
    low a row of the list can be."""
    cells = [_cell(tree, row) for row in _rows_of(tree, listed)]
    places = [cell.place for cell in cells if cell.place is not None]
    whole = len(places) == len(cells) == len(set(places))
    window = _Window(tree, epoch, listed, cells, cells, sound=False)
    if placed is None:
        placed = whole
    boxed = all(
        cell.node.bounds and cell.node.bounds.width and cell.node.bounds.height for cell in cells
    )
    if placed and whole:
        cells.sort(key=lambda cell: cell.place or 0)
    elif boxed:
        cells.sort(key=lambda cell: (cell.box.y, cell.box.x))
    if not cells or not boxed or (placed and not whole):
        return window
    # A row the app keeps alive far from the others, as the focused one, is
    # not next to them.
    room = int(min(least, _least(cells)))
    others = _others(window) if not placed else ([], [])
    runs = [[cells[0]]]
    for above, below in zip(cells, cells[1:]):
        if placed:
            next_to = below.place == (above.place or 0) + 1
        else:
            next_to = not _apart(others, above, below, room)
        if next_to:
            runs[-1].append(below)
        else:
            runs.append([below])
    window.run = max(runs, key=len)
    window.sound = all(_follows(a, b) for a, b in zip(window.run, window.run[1:]))
    if placed:
        window.lo = window.run[0].place or 0
    return window


def _shared(seen: range, window: _Window, start: int) -> range:
    """The places the run shares with ``seen`` if it begins at ``start``."""
    return range(max(start, seen.start), min(start + len(window.run), seen.stop))


def _fits(
    seen: dict[int, _Cell], window: _Window, starts: range, shared: int, mind: Callable[[], None]
) -> list[int]:
    """The places in ``starts`` the run can begin at: all the rows it then
    shares with ``seen`` are the same, and they are at least ``shared``.
    ``mind`` is called between any two of them: the app decides how many rows
    there are to compare, and whether they all say the same."""
    # Without places there is no hole in what was read: a window is only ever
    # joined to another.
    read, run = range(min(seen), max(seen) + 1), window.run
    fits = []
    for start in starts:
        mind()
        both = _shared(read, window, start)
        if len(both) >= shared and all(seen[at].says == run[at - start].says for at in both):
            fits.append(start)
    if len(fits) > 1:
        # Rows of the same name: what else is in them may tell.
        closer = []
        for start in fits:
            mind()
            both = _shared(read, window, start)
            if all(seen[at].full == run[at - start].full for at in both):
                closer.append(start)
        fits = closer or fits
    return fits


# ---------------------------------------------------------------------------
# The walk.
# ---------------------------------------------------------------------------


class _End(Exception):
    """The walk cannot go on."""

    def __init__(self, why: Stopped) -> None:
        super().__init__(why)
        self.why = why


class _Walk:
    """One ``Grant.rows`` or ``Grant.find_row``."""

    def __init__(
        self,
        grant: Grant,
        list_id: int,
        first: int,
        count: int | None,
        timeout: float,
        match: Callable[[Row], bool] | None = None,
        put_back: bool = True,
    ) -> None:
        if not timeout > 0:
            raise ValueError(f"timeout must be positive, not {timeout!r}")
        if first < 0:
            raise ValueError(f"first must not be negative, not {first!r}")
        if count is not None and count < 1:
            raise ValueError(f"count must be positive, not {count!r}")
        self._grant = grant
        self._list_id = list_id
        self._first = first
        self._count = count
        self._match = match
        self._leaves = not put_back
        self._deadline = time.monotonic() + timeout
        self._size = (0, 0)
        #: Whether the rows' own places count. Else a place is counted from the
        #: first row of the first window, until the top of the list is known.
        self._placed: bool | None = None
        self._seen: dict[int, _Cell] = {}
        self._least = math.inf
        #: Whether a row that stays in the tree over a step keeps its node. In
        #: such a list, the same texts in other nodes are other rows.
        self._keeps = False
        self._rows: dict[int, Row] = {}
        #: The rows the app handed over, which no window showed.
        self._handed: dict[int, Row] = {}
        #: The nodes they came with, and the bytes.
        self._held = (0, 0)
        self._top: int | None = None
        self._bottom: int | None = None
        self._total: int | None = None
        self._cut = False
        self._window: _Window | None = None
        self._latest: tuple[Tree, _Window] | None = None
        #: Where the match is, and the places not looked at for one yet.
        self._found: int | None = None
        self._unmatched: set[int] = set()
        #: Whether the rows were looked at with their index known.
        self._numbers = False
        #: Places that have no row in the tree, whatever was tried.
        self._absent: set[int] = set()
        #: Which place was gone for last, and how often in a row.
        self._tried = (0, 0)
        self._origin: tuple[int, int, Bounds | None] = (0, 0, None)
        self.stopped: Stopped | None = None
        self.put_back = True
        #: Pixels per unit of value120, the most seen in one step, and the most
        #: one event moved when it moved less than it was asked to.
        self._rate = 0.0
        self._most: float | None = None
        #: What part of a whole step is taken; less after rows were passed.
        self._share = 1.0
        self._lost = 0
        self._spot = 0
        self._point: tuple[int, int] | None = None
        self._acted = self._turned = -math.inf
        #: How long the latest tree took to read, which nothing interrupts.
        self._slow = 0.0
        #: Whether the last turn moved nothing.
        self._dead = False
        #: The wheel's turns that moved the rows, added up, and those since
        #: that moved nothing the tree shows.
        self._net = self._unseen = 0
        #: Whether the latest window is of after the latest turn.
        self._sure = True
        #: Whether the rows were ever seen to follow the wheel, and whether an
        #: end is being tried that the list has not given way from.
        self._followed = self._doubt = False

    # -- the call -------------------------------------------------------------

    def run(self) -> None:
        began = time.monotonic()
        try:
            self._begin()
            if self._match is None and self._wanted() is not None:
                self._ask_app()
            if self._wanted() is not None:
                self._walk()
        except _End as end:
            # The last window may have had the last rows, whatever it lacked. A
            # hand is told of in any case, and ends all that is done here.
            late = end.why is Stopped.PHYSICAL_INPUT or self._wanted() is not None
            self.stopped = end.why if late else None
        turned = self._turned > -math.inf
        self.put_back = not turned
        leaves = self._leaves and self._found is not None
        if self.stopped in (Stopped.PHYSICAL_INPUT, Stopped.GONE) or not (turned or leaves):
            return
        now = time.monotonic()
        self._deadline = max(self._deadline, now + max(_BACK_S, now - began))
        try:
            if leaves:
                self._bring()
            else:
                self.put_back = self._find_again() and self._go_back()
        except _End as end:
            if leaves or end.why is Stopped.PHYSICAL_INPUT:
                self.stopped = end.why
        if leaves:
            self.put_back = self._turned == -math.inf

    def _ask_app(self) -> None:
        """Ask the app for the rows the tree lacks, and keep those it hands
        over. What is wanted after that is walked for."""
        tree_only = self._top, self._total, self._bottom, self._cut, self._seen, self._rows
        if not self._placed:
            # Nothing says where the tree's rows belong. Those handed over say
            # it, so then all that is wanted comes from the app or none of it.
            self._top, self._bottom, self._seen, self._rows = 0, None, {}, {}
        ended = True
        try:
            at = None
            while (wanted := self._wanted()) not in (None, at):
                at = wanted
                assert at is not None
                if not self._hand_over(at):
                    break
            ended = False
        finally:
            some = bool(self._handed) if ended else self._wanted() is None
            if not self._placed and not some:
                self._handed.clear()
                self._top, self._total, self._bottom, self._cut, self._seen, self._rows = tree_only

    def _known(self, place: int) -> Row | None:
        return self._handed.get(place) or self._rows.get(place)

    def _hand_over(self, at: int) -> bool:
        """Ask for the missing rows from ``at`` on: whether the app hands over
        the rows of this list at all.

        A row that is known at either end is asked for again. The list can
        change between two answers, and the one row then stands elsewhere.
        """
        start = at - 1 if at and self._known(at - 1) else at
        ends = [start + MAX_ROWS_PER_REQUEST, MAX_ROW_END]
        ends += [self._first + self._count] if self._count is not None else []
        ends += [self._total] if self._total is not None else []
        ends += [min(later) + 1] if (later := [seen for seen in self._seen if seen > at]) else []
        end = min(ends)
        if end <= at:
            return False
        came = self._rows_from(start, end)
        if came == 1 and start < at:
            # That one again: the list ends there, or the app gives one a time.
            came = self._rows_from(at, end)
        return came is not None

    def _rows_from(self, start: int, end: int) -> int | None:
        """Ask for the rows from ``start`` up to ``end``: how many came, or
        ``None`` when the app does not hand this list's over."""
        nodes, size = self._held
        if nodes >= MAX_TREE_NODES or size >= MAX_TREE_BYTES:
            raise _End(Stopped.FULL)
        if time.monotonic() >= self._deadline:
            raise _End(Stopped.TIMEOUT)
        answer = self._use(partial(self._grant._ask_rows, self._list_id, start, end - start))
        if answer is None:
            return None
        tree, version, more = answer
        self._held = nodes + len(tree), size + more
        listed = tree.root
        assert listed is not None
        rows = {
            place: _row(tree, version, _cell(tree, node), place, drawn=False)
            for place, node in enumerate(tree.children(listed), start)
        }
        for place, row in rows.items():
            if (known := self._known(place)) and not _alike(known, row):
                raise _End(Stopped.CHANGED)
        self._handed |= {place: row for place, row in rows.items() if place not in self._seen}
        total = listed.row_count if listed.role in _TABLES else listed.size_of_set
        if total is not None and (not rows or total >= start + len(rows)):
            # The app's own word of its own data, later than the tree's.
            self._total, self._cut = total, False
        elif not rows and self._total is None and max(self._seen, default=-1) < start:
            self._bottom = start - 1  # it has none from here on
        return len(rows)

    def _walk(self) -> None:
        """Read until nothing more is wanted."""
        if Verb.ACTUATE_POINTER not in self._grant.effective_verbs:
            raise _End(Stopped.NO_POINTER)
        if not self._now.sound:
            raise _End(Stopped.NOT_FOLLOWED)
        self._measure()
        self._origin = self._stands()
        if not self._placed and self._all_is_shown(self._now):
            self._top, self._bottom = self._now.lo, self._now.hi
        while (wanted := self._wanted()) is not None:
            self._go(wanted)

    def _measure(self) -> None:
        if not self._grant._view._size:
            self._use(self._grant.observe)
        self._size = self._grant._view._size or (0, 0)

    def _begin(self) -> None:
        """Read the first window, and take what the tree has."""
        obs = self._observe()
        listed = obs.tree.nodes.get(self._list_id)
        if listed is None:
            raise NodeInvalidated(
                f"node {self._list_id} is not in the tree at version {obs.version}",
                node_id=self._list_id,
                version=obs.version,
            )
        if listed.rows is None:
            raise ValueError(f"{listed!r} is not a list, table, grid or tree, and has no rows")
        window = self._still(None)
        assert window is not None
        rows, cells = window.listed.rows, window.cells
        places = {cell.place for cell in cells}
        self._placed = bool(cells) and None not in places and len(places) == len(cells)
        if rows is not None and rows.state is Completeness.COMPLETE:
            # All of them, by the app's own count, so the first is the first.
            self._placed = self._placed and places == set(range(len(cells)))
            window.run, window.lo = cells, 0
            self._top, self._bottom = 0, len(cells) - 1
        elif self._placed:
            self._top = 0
        self._take(window)

    @property
    def _now(self) -> _Window:
        assert self._window is not None
        return self._window

    def _wanted(self) -> int | None:
        """The next place to read, or ``None`` when there is nothing more to."""
        self._look_for_match()
        if self._found is not None:
            return None
        if self._top is None:
            whole = self._total is not None and len(self._seen) == self._total
            if not whole:
                return min(self._seen, default=0) - 1
            self._top = min(self._seen)
        self._look_for_match()
        if self._found is not None:
            return None
        at = self._top + self._first
        ends = [self._top + self._total] if self._total is not None else []
        ends += [at + self._count] if self._count is not None else []
        ends += [self._bottom + 1] if self._bottom is not None else []
        while not ends or at < min(ends):
            if not any(at in known for known in (self._seen, self._handed, self._absent)):
                return at
            at += 1
        return None

    def _go(self, wanted: int) -> None:
        """One move towards the place ``wanted``."""
        window = self._now
        self._tried = (wanted, self._tried[1] + 1 if self._tried[0] == wanted else 1)
        if self._tried[1] > 2 * _LOST:
            raise _End(Stopped.NOT_JOINED)
        if self._placed and window.lacks(wanted):
            if self._tried[1] > _DEAD_STEPS:
                self._absent.add(wanted)
                if len(self._absent) > _LOST:
                    raise _End(Stopped.NOT_JOINED)
                return
            # Its node was lost. Far enough away the app drops the row, and
            # makes it anew for the way back.
            away = 2 * len(window.cells)
            last = math.inf if self._total is None else self._total - 1
            self._seek(wanted - away if wanted >= away else int(min(wanted + away, last)))
            self._seek(wanted, around=True)
        elif wanted == window.hi + 1:
            self._step(1)
        elif wanted == window.lo - 1:
            self._step(-1)
        elif self._placed:
            self._seek(wanted, around=True)
        else:
            # Only rows that were read before say where a window belongs, so
            # those in between are read too.
            towards = 1 if wanted > window.hi else -1
            edge = max(self._seen) if towards > 0 else min(self._seen)
            if window.lo <= edge <= window.hi:
                self._step(towards)
            else:
                self._seek(edge)

    # -- reading --------------------------------------------------------------

    def _use(self, use: Callable[[], _T]) -> _T:
        try:
            return patiently(use, self._deadline)
        except RateLimited:
            raise _End(Stopped.TIMEOUT) from None

    def _observe(self) -> TreeObservation:
        synthetic = self._grant._view._tree_cache.accept_synthetic
        return self._use(partial(self._grant.observe_tree, accept_synthetic=synthetic))

    def _still(self, before: _Window | None, towards: int = 0) -> _Window | None:
        """Observe until the list stands still, and the window it then shows:
        ``before`` itself when nothing moved, ``None`` for one with no rows or
        one that fits nowhere."""
        start = since = time.monotonic()
        window: _Window | None = None
        key: tuple[object, ...] | None = None
        was = before.key() if before else None
        while True:
            self._mind(self._slow)
            began = time.monotonic()
            obs = self._observe()
            listed = obs.tree.nodes.get(self._list_id)
            if listed is None or listed.rows is None:
                raise _End(Stopped.GONE)
            now = time.monotonic()
            if window is None or obs.tree is not window.tree:
                window = _look(obs.tree, obs.version, listed, self._placed, self._least)
                if window.key() != key or window.moving():
                    key, since = window.key(), now
            self._slow = time.monotonic() - began
            stood = now - since
            if before is None:
                # What the tree has is taken as it is, once it had its time.
                if stood >= _STEADY_S and (window.sound or now - start >= _DOUBT_S):
                    return window
                if now - start >= _SETTLE_S:
                    return window
            elif key == was:
                if now - start >= max(_STILL_S, _STEADY_S):
                    return before
            elif not window.cells:
                if stood >= _DOUBT_S:
                    return None
            elif stood >= _STEADY_S and window.sound:
                if self._join(window, before, towards):
                    self._doubt, self._followed = False, True
                    self._take(window)
                    return window
                if stood >= _DOUBT_S:
                    if self._placed:
                        raise _End(Stopped.CHANGED)
                    return None
            if before is not None and now - start >= _SETTLE_S:
                raise _End(Stopped.NOT_FOLLOWED)
            if now >= self._deadline:
                raise _End(Stopped.TIMEOUT)
            self._pause(_POLL_S)

    def _join(self, window: _Window, before: _Window, towards: int) -> bool:
        """Find out where ``window`` belongs, and whether it fits there."""
        if self._placed:
            return all(
                self._seen[cell.place].says == cell.says
                for cell in window.cells
                if cell.place is not None and cell.place in self._seen
            )
        size = len(window.run)
        shared = min(_SHARED, max(1, len(before.run) // 2), max(1, size // 2))
        if towards > 0:
            starts = range(before.lo, before.hi + 1)
        elif towards < 0:
            starts = range(before.lo - size + 1, before.lo + 1)
        else:
            starts = range(min(self._seen) - size + 1, max(self._seen) + 1)
        fits = _fits(self._seen, window, starts, shared, self._mind_both)
        read = range(min(self._seen), max(self._seen) + 1)

        def kept(start: int) -> list[bool]:
            """Of each shared row, whether it is in the element it was in. That
            says nothing where a list that hands its elements on would have
            them the same: when no row left, or none is thought to have."""
            self._mind_both()
            return [
                self._seen[at].node.id == window.run[at - start].node.id
                and (self._keeps or start != before.lo)
                for at in _shared(read, window, start)
            ]

        if len(fits) > 1:
            fits = [start for start in fits if all(kept(start))]
        if len(fits) != 1:
            return False
        both = kept(fits[0])
        if towards and self._keeps and not any(both):
            return False
        if not all(both) and self._repeats(window, fits[0], _shared(read, window, fits[0])):
            return False
        self._keeps = self._keeps or bool(towards and all(both))
        window.lo = fits[0]
        return True

    def _repeats(self, window: _Window, start: int, shared: range) -> bool:
        """Whether the ``shared`` rows all say one thing that more than one row
        says: then any of those could be the ones that are seen again."""
        says = self._seen[shared[0]].says
        if any(self._seen[at].says != says for at in shared):
            return False
        return len(shared) > 1 or any(
            at not in shared and cell.says == says
            for at, cell in itertools.chain(self._seen.items(), enumerate(window.run, start))
        )

    def _take(self, window: _Window) -> None:
        """Keep the rows of a window that fits. The latest read of a row is the
        one to act on it at."""
        self._window, self._sure = window, True
        if window.sound:
            self._least = min(self._least, _least(window.cells))
        self._net, self._unseen = self._net + self._unseen, 0
        rows = window.listed.rows
        assert rows is not None
        self._total = rows.total
        if rows.state is Completeness.PARTIAL and (rows.total or 0) <= rows.present:
            self._cut = True  # the shim left some out, and only it knows where
        placed = [(window.lo + at, cell) for at, cell in enumerate(window.run)]
        if self._placed:
            placed = [(cell.place, cell) for cell in window.cells if cell.place is not None]
        for at, cell in placed:
            old = self._seen.get(at)
            if old is None or (old.says, old.full) != (cell.says, cell.full):
                self._unmatched.add(at)
            self._seen[at] = cell
            self._rows[at] = _row(window.tree, window.epoch, cell, at if self._placed else None)
        # A total below what is there counts something else.
        there = max(self._seen, default=-1) + 1 if self._placed else len(self._seen)
        if self._total is not None and there > self._total:
            self._total = None

    def _look_for_match(self) -> None:
        if self._match is None or self._found is not None:
            return
        if self._first and self._top is None:
            return  # which row is `first` is not known yet
        if self._top is not None and not self._numbers:
            # Those looked at before were given without their index.
            self._numbers = True
            self._unmatched.update(self._rows)
        least = self._top + self._first if self._first and self._top is not None else -math.inf
        unmatched, self._unmatched = self._unmatched, set()
        for at in sorted(unmatched):
            if at >= least and self._match(self._numbered(at)):
                self._found = at
                return

    def _numbered(self, at: int) -> Row:
        """The row read at ``at``, with its index if that is known."""
        row = self._rows[at]
        return row if self._top is None else replace(row, index=at - self._top)

    # -- the wheel ------------------------------------------------------------

    def _act(self, use: Callable[[], None]) -> None:
        try:
            self._use(use)
        except Preempted:
            raise _End(Stopped.PHYSICAL_INPUT) from None
        self._acted = time.monotonic()

    def _pause(self, seconds: float) -> None:
        """Wait, with an eye on whether a person took over."""
        until = time.monotonic() + seconds
        while (left := until - time.monotonic()) > 0:
            nap = min(left, _POLL_S)
            self._mind(nap)
            time.sleep(nap)

    def _mind(self, ahead: float = 0.0) -> None:
        """Before something that takes ``ahead`` seconds: put the pointer where
        it is, if the next act would come too late to see a short touch."""
        if self._point and time.monotonic() + ahead - self._acted >= _HAND_S:
            self._act(partial(self._grant.pointer.move, *self._point))

    def _mind_both(self) -> None:
        """The same in a long comparison, which must also end in time."""
        if time.monotonic() >= self._deadline:
            raise _End(Stopped.TIMEOUT)
        self._mind()

    def _shown(self, window: _Window) -> Bounds | None:
        """The part of the view the window's rows are in."""
        region = _region(window.tree, window.listed, self._size)
        root = window.tree.root
        if region and root is not None and root.bounds:
            # Under a `node:` grant the pointer may stand only in that node.
            region = _cut(region, root.bounds)
        boxes = [cell.box for cell in window.run]
        left = min(box.x for box in boxes)
        right = max(box.x + box.width for box in boxes)
        top, bottom = boxes[0].y, max(box.y + box.height for box in boxes)
        rows = Bounds(left, top, max(right - left, 1), max(bottom - top, 1))
        return _cut(region, rows) if region else None

    def _turn(self, window: _Window, value120: int, events: int = 1) -> None:
        """Turn the wheel over the rows."""
        shown = self._shown(window)
        spots = _spots(window.tree, window.listed, shown, _AMONG_ROWS) if shown else []
        if not spots:
            raise _End(Stopped.OUT_OF_VIEW)
        view = _view(window.tree, window.listed, self._size)
        x, y = spots[self._spot % len(spots)]
        arrived = self._point is None
        self._point = (x - view.x, y - view.y)
        self._act(partial(self._grant.pointer.move, *self._point))
        if arrived:
            self._pause(_ARRIVE_S)
        elif self._dead:
            self._pause(self._turned + _FORGET_S - time.monotonic())
        self._dead = self._sure = False
        for _ in range(events):
            self._act(partial(self._grant.pointer.scroll, Axis.VERTICAL, value120))
            self._turned = time.monotonic()
            self._unseen += value120

    def _moved_nothing(self) -> None:
        """The next turn is somewhere else, and late enough not to count as the
        same scroll."""
        self._spot += 1
        self._dead = True

    def _units(self, window: _Window) -> int:
        """How much wheel moves the rows by less than what is shown of them."""
        shown = self._shown(window)
        tallest = max(cell.box.height for cell in window.run)
        extent = shown.height if shown else tallest
        goal = max(extent - _SHARED * tallest, extent / 3) * self._share
        units = goal / self._rate if self._rate else _NOTCH * self._share
        return max(1, min(round(units), _JUMP))

    def _step(self, towards: int) -> None:
        """Move the list by a little less than what is shown, so that the next
        window shares rows with this one."""
        before = self._now
        for dead in range(_DEAD_STEPS):
            units = self._units(before)
            if dead:
                units = max(units, _NOTCH)  # an app may count whole notches
            self._turn(before, towards * units)
            read = len(self._seen)
            window = self._still(before, towards)
            if window is None:
                self._recover(before, -towards)
                return
            if window is not before:
                moved = self._moved(before, window)
                if not moved and not self._rate:
                    # No row is in both, which only places let through.
                    moved = round((window.lo - before.lo) * before.pitch())
                if not self._rate:
                    self._share = 1.0  # what was passed so far, was by guessing
                self._rate = max(self._rate, abs(moved) / units)
                if moved * towards < 0:
                    self._tried = (0, 0)  # a tall row takes many steps
                if len(self._seen) > read:
                    self._lost = 0
                return
            self._moved_nothing()
        self._edge(towards)

    @staticmethod
    def _moved(before: _Window, window: _Window) -> int:
        """How far down a row both windows show has come."""
        for at in range(max(before.lo, window.lo), min(before.hi, window.hi) + 1):
            return window.run[at - window.lo].box.y - before.run[at - before.lo].box.y
        return 0

    def _recover(self, before: _Window, towards: int) -> None:
        """Rows were passed, or the list shows none: turn back until a window
        fits, and take smaller steps from there. (GTK 4 answers a long first
        scroll by taking its rows out of the tree, and puts the new ones in at
        the next.)"""
        self._lost += 1
        back = max(self._units(before), _NOTCH if not self._rate else 1)
        self._share /= 2
        for _ in range(2 * _LOST if self._lost <= _LOST else 0):
            self._turn(before, towards * back)
            window = self._still(before)
            if window is before:
                self._unseen, self._sure = 0, True
            if window is not None:
                return
        raise _End(Stopped.NOT_JOINED)

    def _seek(self, wanted: int, *, around: bool = False) -> None:
        """Bring the row at ``wanted`` into the window, over any distance; with
        ``around``, or the rows around it when that one is not there.

        One event for all of it, which GTK 4 and Qt follow. Firefox moves by a
        page at most for one event, however large, so once an event fell short
        by much, many are sent in one go. How far those take it cannot be told
        beforehand: each time the window says where it is.
        """
        dead = worse = 0
        while not self._now.lo <= wanted <= self._now.hi:
            before = self._now
            if around and (wanted in self._seen or before.lacks(wanted)):
                return
            if not self._rate:
                self._step(1 if wanted > before.hi else -1)
                if self._now is before:
                    raise _End(Stopped.NOT_FOLLOWED)
                continue
            off = wanted - (before.lo + before.hi) / 2
            towards = 1 if off > 0 else -1
            distance = abs(off) * before.pitch()
            events = 1
            if self._most is not None:
                # As many as surely fall short, and a last one of the right size.
                events = max(1, min(_BURST, int(distance / self._most)))
                distance = min(distance, 1.5 * self._most)
            units = max(1, min(round(distance / self._rate), _JUMP))
            if dead:
                units = max(units, _NOTCH)  # as in _step
            self._turn(before, towards * units, events)
            window = self._still(before)
            if window is None:
                self._recover(before, -towards)
                window = self._now
            if window.lo == before.lo:
                dead += 1
                if dead >= _DEAD_STEPS:
                    raise _End(Stopped.NOT_FOLLOWED)
                self._moved_nothing()
                continue
            dead = 0
            went = abs(window.lo - before.lo) * before.pitch()
            if events == 1 and went < min(distance, units * self._rate) / 2:
                self._most = max(went, before.pitch(), self._most or 0)
            # The first turn says too little when the list's end cut it short,
            # and with that this would pass the row forever, up and down. What
            # is learned here is at most what the rows moved by: too quick a
            # pace would make every turn after it too small.
            moved = abs(self._moved(before, window))
            if not moved:
                least = min(before.pitch(), window.pitch())
                moved = abs(window.lo - before.lo) * least
            self._rate = max(self._rate, moved / (events * units))
            left = abs(wanted - (window.lo + window.hi) / 2)
            worse = worse + 1 if left >= abs(off) else 0
            if worse >= _LOST:
                raise _End(Stopped.NOT_JOINED)

    # -- the ends -------------------------------------------------------------

    def _edges(self, window: _Window) -> tuple[bool, bool]:
        """Whether the first row stands whole at the list's top, and the last
        at its bottom, with no room for another beyond."""
        region = _region(window.tree, window.listed, self._size)
        box = window.listed.bounds
        if region is None or box is None:
            return False, False
        first, last = window.run[0], window.run[-1]
        if first is not last and last.box.y < first.bottom:
            return False, False  # side by side: how far it goes is not seen here
        top = first.box.y >= region.y - _SLACK and first.box.y - box.y < first.box.height
        end = box.y + box.height
        bottom = (
            last.bottom <= region.y + region.height + _SLACK
            and min(end, region.y + region.height) - last.bottom < last.box.height
            and end - last.bottom < last.box.height
        )
        return top, bottom

    def _edge(self, towards: int) -> None:
        """The wheel moved nothing. That is the list's end if it looks like it,
        nothing says otherwise, and the list gives way the other way."""
        window = self._now
        at_top, at_bottom = self._edges(window)
        if towards < 0:
            no_end = self._placed or not at_top
        else:
            no_end = self._total is not None or not at_bottom
        if no_end:
            raise _End(Stopped.NOT_FOLLOWED)
        # A tree that does not follow its list can look like an end too, so
        # until the rows have moved nothing is known. What moved nothing at an
        # end is no turn to take back.
        self._doubt = True
        turned, self._unseen, self._sure = self._unseen, 0, True
        self._turn(window, -turned // _DEAD_STEPS)
        after = self._still(window, -towards)
        if after is window:
            # At the top the list was where it seemed: the tree was new then.
            self._unseen += turned if towards > 0 else 0
            raise _End(Stopped.NOT_FOLLOWED)
        self._doubt, self._followed = False, True
        if towards < 0:
            self._top = window.lo
        else:
            self._bottom = window.hi
        if after is None:
            self._recover(window, towards)

    def _all_is_shown(self, window: _Window) -> bool:
        """Whether there is room left under the last row of a list that is all
        in view: it has nothing to scroll, and both its ends are there."""
        region = _region(window.tree, window.listed, self._size)
        box = window.listed.bounds
        if region is None or box is None or len(window.run) < len(window.cells):
            return False
        last = window.run[-1]
        return (
            self._edges(window)[0]
            and box.y + box.height <= region.y + region.height + _SLACK
            and box.y + box.height - last.bottom >= last.box.height
        )

    # -- to the match ---------------------------------------------------------

    def _bring(self) -> None:
        """Leave the list with the match where it can be acted on: in the tree,
        and in view.

        A tree does not always say where the box ends that a web list is seen
        in, and the rows past its edge are in the tree too: a click on one
        lands on what is drawn there. Then the match is brought near the
        middle of the rows, or as near as the list goes, and the app is asked
        for the rest: only it knows of a box that shows less than half of them.
        """
        at = self._found
        assert at is not None
        if Verb.ACTUATE_POINTER not in self._grant.effective_verbs or not self._now.sound:
            return
        rows = self._now.listed.rows
        assert rows is not None
        self._measure()
        if not self._now.lo <= at <= self._now.hi:
            self._seek(at)
        if rows.state is Completeness.COMPLETE or self._all_is_shown(self._now):
            return
        # A browser is a scroll view itself, so only the nearest of what clips
        # the list says anything about the box it is in.
        for above in _above(self._now.tree, self._now.listed):
            if above.role is NodeRole.SCROLL_VIEW:
                return
            if above.role in _CLIPS:
                break
        dead = 0
        for _ in range(4 * _LOST):
            window = self._now
            top, end = window.run[0].box.y, window.run[-1].bottom
            box = window.run[at - window.lo].box
            off = box.y + box.height // 2 - (top + end) // 2
            if abs(off) <= (end - top) // 10:
                self._ask_reveal(at)
                return
            towards = 1 if off > 0 else -1
            units = max(1, min(round(abs(off) / self._rate), _JUMP)) if self._rate else _NOTCH
            if dead:
                units = max(units, _NOTCH)
            self._turn(window, towards * units)
            after = self._still(window, towards)
            if after is None:
                self._recover(window, -towards)
            elif after is window:
                dead += 1
                self._moved_nothing()
                if dead == _DEAD_STEPS:
                    # At an end, the rows on this side of the middle are seen.
                    at_top, at_bottom = self._edges(window)
                    if at_top if towards < 0 else at_bottom:
                        self._ask_reveal(at)
                        return
                    raise _End(Stopped.NOT_FOLLOWED)
                continue
            else:
                self._rate = max(self._rate, abs(self._moved(window, after)) / units)
            dead = 0
            if not self._now.lo <= at <= self._now.hi:
                self._seek(at)
        raise _End(Stopped.NOT_FOLLOWED)

    def _ask_reveal(self, at: int) -> None:
        """Ask the app to show the match (``reveal_node``), until that moves
        nothing: it is in view then, or the app does not answer. A list that
        moves can draw the row in another element, which is asked for anew."""
        for _ in range(_LOST):
            window = self._now
            node = window.run[at - window.lo].node
            ask = partial(self._grant.actuate, reveal(node.id), expected_epoch=window.epoch)
            try:
                self._act(ask)
            except StaleEpoch:
                raise _End(Stopped.CHANGED) from None
            after = self._still(window)
            if after is window:
                return
            self._turned = time.monotonic()
            if after is None or not after.lo <= at <= after.hi:
                break
        raise _End(Stopped.NOT_FOLLOWED)

    # -- back to where it was -------------------------------------------------

    def _stands(self) -> tuple[int, int, Bounds | None]:
        """Where the list stands: a row near the middle of what is shown, its
        y, and where the box around the list is, which another scroll moves."""
        window = self._now
        at = len(window.run) // 2
        around = window.tree.parent(window.listed)
        return window.lo + at, window.run[at].box.y, around.bounds if around else None

    def _find_again(self) -> bool:
        """After a turn that was not followed or not read to its end: where the
        list stands now."""
        if self._sure:
            return True
        before, turned = self._now, self._unseen
        if self.stopped is Stopped.NOT_FOLLOWED:
            # The tree is no guide, so all that was turned is turned back. Only
            # if that moves the rows can they tell where the list is.
            turned += self._net
        if turned:
            events = -(-abs(turned) // _JUMP)
            if events > _BURST:
                return False
            self._turn(before, -int(turned / events), events)
        window = self._still(None)
        if window is None or not window.sound or not self._join(window, before, 0):
            return False
        if self.stopped is Stopped.NOT_FOLLOWED and window.key() == before.key():
            return False
        self._take(window)
        return True

    def _go_back(self) -> bool:
        """Bring the list to where it stood, and whether it is known to be
        there: a tree that was not seen to follow the wheel cannot say."""
        anchor, y, around = self._origin
        if anchor not in self._seen:
            return False
        dead, rate = 0, self._rate
        while dead < _DEAD_STEPS:
            window = self._now
            if not window.lo <= anchor <= window.hi:
                self._seek(anchor)
                continue
            off = window.run[anchor - window.lo].box.y - y
            if abs(off) <= _SLACK:
                # Its rectangle may have come before what it says.
                self._pause(_STILL_S)
                after = self._still(None)
                if after is None or not after.sound or not self._join(after, window, 0):
                    return False
                if after.key() != window.key():
                    self._take(after)
                    dead += 1
                    continue
                parent = window.tree.parent(window.listed)
                stands = (parent.bounds if parent else None) == around
                return stands and not self._doubt and self._followed
            units = max(1, min(round(abs(off) / rate), _JUMP)) if rate else _NOTCH
            self._turn(window, units if off > 0 else -units)
            after = self._still(window)
            if after is None:
                self._recover(window, 1 if off < 0 else -1)
                after = self._now
            if not after.lo <= anchor <= after.hi:
                dead += 1
                continue
            now = after.run[anchor - after.lo].box.y - y
            rate = abs(now - off) / units or rate
            if abs(now) >= abs(off):
                dead += 1
                self._moved_nothing()
        return False

    # -- what came of it ------------------------------------------------------

    def result(self) -> ListRows:
        """The rows read, and what is known about the others."""
        nowhere = Gap(None, None)
        if self._top is None:
            rows = tuple(self._rows[at] for at in sorted(self._rows))[: self._count]
            return ListRows(
                rows,
                Completeness.PARTIAL,
                self._total,
                missing=(nowhere,),
                next=None,
                stopped=self.stopped,
                put_back=self.put_back,
            )
        first, top = self._first, self._top
        # One that is on screen as well is given as it is there, to act on.
        read = {at - top: row for at, row in (self._handed | self._rows).items() if at >= top}
        end = self._total
        if end is None and self._bottom is not None:
            end = self._bottom - top + 1
        until = None if self._count is None else first + self._count
        if end is not None:
            until = max(first, end if until is None else min(until, end))
        places = [at for at in sorted(read) if at >= first and (until is None or at < until)]
        gaps: list[Gap] = []
        at = first
        for place in places:
            if place > at:
                gaps.append(Gap(at, place))
            at = place + 1
        if self._found is None and (until is None or at < until):
            gaps.append(Gap(at, until if end is not None else None))
        following = gaps[0].first if gaps else at
        if end is not None and not gaps and at >= end:
            following = None
        if self._cut and not gaps:
            gaps.append(nowhere)
        rows = tuple(replace(read[place], index=place) for place in places)
        whole = not gaps and first == 0 and end is not None and len(rows) == end
        state = Completeness.PARTIAL
        if whole:
            state = Completeness.UNKNOWN if self._total is None else Completeness.COMPLETE
        stopped = self.stopped
        if whole and stopped is not Stopped.PHYSICAL_INPUT:
            stopped = None  # the last rows came when the list was put back
        return ListRows(rows, state, self._total, tuple(gaps), following, stopped, self.put_back)

    def found(self) -> Row | None:
        """The match, as it was last read."""
        return None if self._found is None else self._numbered(self._found)


def _matcher(match: str | Callable[[Row], bool]) -> Callable[[Row], bool]:
    if callable(match):
        return match
    if not isinstance(match, str):
        raise TypeError(f"match must be a str or a callable, not {type(match).__name__}")

    def says(row: Row) -> bool:
        return match == row.text or match in row.said

    return says


def read_rows(grant: Grant, list_id: int, first: int, count: int, timeout: float) -> ListRows:
    """What :meth:`Grant.rows <vitrin_os.client.Grant.rows>` does."""
    walk = _Walk(grant, list_id, first, count, timeout)
    walk.run()
    return walk.result()


def find_row(
    grant: Grant,
    list_id: int,
    match: str | Callable[[Row], bool],
    first: int,
    timeout: float,
    put_back: bool,
) -> FoundRow:
    """What :meth:`Grant.find_row <vitrin_os.client.Grant.find_row>` does."""
    walk = _Walk(grant, list_id, first, None, timeout, _matcher(match), put_back)
    walk.run()
    return FoundRow(walk.found(), walk.result())
