# SPDX-License-Identifier: Apache-2.0
"""``Grant.rows`` and ``Grant.find_row``: a list whose rows are not all in the
tree (P2.2.11).

What the SDK decides, against a list simulated here with its own clock. Each
way it misbehaves is one a real toolkit was measured to have: an element's
text that comes before its place, a wheel event that moves a page at most, one
that is lost, a tree that stops following the list, rows gone from the tree
after a long scroll. What a simulated list cannot say is whether a real one
behaves like it; ``tests/integration/test_real_rows.py`` is the real chain.
"""

from __future__ import annotations

import bisect
import itertools
import math
import time
from dataclasses import replace
from types import SimpleNamespace

import pytest

from vitrin_os import (
    Axis,
    Bounds,
    Completeness,
    Gap,
    Node,
    NodeInvalidated,
    NodeRole,
    Preempted,
    RateLimited,
    Reveal,
    Revoked,
    RowsBusy,
    RowsFailed,
    RowsTimedOut,
    StaleEpoch,
    Stopped,
    Tree,
    TreeObservation,
    Verb,
    listwalk,
    viewport,
)
from vitrin_os.client import Grant
from vitrin_os.protocol import MAX_TREE_BYTES, MAX_TREE_NODES
from vitrin_os.tree import _count_rows

VIEW = Bounds(0, 0, 400, 300)
BAND = 8  # the view is this much higher than the window, which is in its middle
LIST = Bounds(0, 20, 400, 200)
WINDOW_ID, BOX_ID, LIST_ID, BELOW_ID, CHROME_ID, PAGE_ID, APP_ID = range(1, 8)
HAND_S = 0.5  # how long the core holds an act off after a hand was there


class App:
    """A grant over a realm that shows one virtualized list.

    ``log`` is every pointer request in order, with the time it came at, and
    ``asks`` every request for rows, as ``(first, count)``.
    """

    id = 7
    rows = Grant.rows
    find_row = Grant.find_row

    def __init__(self, monkeypatch, texts=120, **how) -> None:
        self.texts = [f"Row {n}" for n in range(texts)] if isinstance(texts, int) else texts
        heights = how.get("heights", [20])
        self.tops = [
            0,
            *itertools.accumulate(heights[n % len(heights)] for n in range(len(self.texts))),
        ]
        #: What the app says of its rows.
        self.places = how.get("places", True)
        self.total = how.get("total", True)
        over = how.get("over", 2)  # rows drawn past each edge, or past (top, bottom)
        self.over = over if isinstance(over, tuple) else (over, over)
        #: Shows a row when it is asked to, as Firefox does. Else it says nothing.
        self.answers = how.get("answers", False)
        #: The same elements for other rows, as a list that reuses them.
        self.reuses = how.get("reuses", False)
        #: The list's own node is all of its rows high, as on the web, and
        #: nothing says that the box around it scrolls.
        self.web = how.get("web", False)
        #: Over the window is the application, with a size of 0x0 (Chromium).
        self.sizeless = how.get("sizeless", False)
        self.px_per_notch = how.get("px_per_notch", 77)
        self.whole_notches = how.get("whole_notches", False)
        self.page_at_most = how.get("page_at_most", False)
        self.lag = how.get("lag", 0.0)
        self.glide = how.get("glide", 0.0)
        #: Seconds a reused element's place and rectangle come after its text.
        self.late_places = how.get("late_places", 0.0)
        self.loses = how.get("loses", 0)  # wheel events, the first ones
        #: From this offset on the tree keeps what it has.
        self.freezes_at = how.get("freezes_at", math.inf)
        self.empties = how.get("empties", False)  # after a long scroll
        #: (row, whether it has a node once it was scrolled away and is back).
        self.lost_node = how.get("lost_node", ())
        self.kept_row = how.get("kept_row")  # stays in the tree when scrolled away
        self.hand_at = how.get("hand_at", math.inf)
        self.refuses = how.get("refuses")
        self.budget = how.get("budget")
        self.rate = how.get("rate", 20.0)
        self.scoped = how.get("scoped", False)
        self.effective_verbs = how.get("verbs", Verb.OBSERVE | Verb.ACTUATE_POINTER)
        self.at_step = how.get("at_step")  # called after each wheel event
        #: What the app does when it is asked for rows (:func:`_handing`):
        #: ``None`` for one that cannot be asked, as most.
        self.hands = how.get("hands")
        self.asks: list[tuple[int, int]] = []
        self.stale = how.get("stale", False)  # whatever is asked of a node

        self.now = 0.0
        self.start = float(how.get("start", 0))
        self.moves: list[tuple[float, float]] = [(-100.0, self.start)]
        self.log: list[tuple] = []
        self.at = (0, 0)
        self.version = 1
        self.gone = False
        self._ids: dict[int, int] = {}
        self._came: set[int] = set()
        self._left: set[int] = set()
        self._next_id = itertools.count(1000)
        self._frozen: Tree | None = None
        self._last: Tree | None = None
        self.pointer = SimpleNamespace(move=self._move, scroll=self._scroll)
        self._view = SimpleNamespace(
            _size=None,
            _tree_cache=SimpleNamespace(version=0, tree=None, accept_synthetic=False),
        )
        clock = SimpleNamespace(monotonic=lambda: self.now, sleep=self._sleep)
        monkeypatch.setattr(viewport, "time", clock)
        monkeypatch.setattr(listwalk, "time", clock)

    def _sleep(self, seconds: float) -> None:
        assert seconds > 0
        self.now += seconds
        if self.budget is not None:
            self.budget = min(self.rate, self.budget + self.rate * seconds)

    # -- the app ------------------------------------------------------------

    @property
    def offset(self) -> float:
        return self.moves[-1][1]

    def _shown(self, ago: float = 0.0) -> float:
        offset = self.moves[0][1]
        for start, to in self.moves[1:]:
            done = self.now - ago - start - self.lag
            if done < 0:
                break
            offset = offset + (to - offset) * done / self.glide if done < self.glide else to
        return offset

    def scroll_to(self, offset: float) -> None:
        end = max(0.0, float(self.tops[-1] - LIST.height))
        self.moves.append((self.now, max(0.0, min(offset, end))))

    def _drawn(self, offset: float) -> range:
        first = bisect.bisect_right(self.tops, offset) - 1 - self.over[0]
        last = bisect.bisect_left(self.tops, offset + LIST.height) + self.over[1]
        return range(max(0, first), min(len(self.texts), last))

    def _specs(self) -> list[tuple]:
        """``(row whose text it is, row whose place it is at)`` of each element."""
        offset, late = self._shown(), self._shown(self.late_places)
        drawn = list(self._drawn(offset))
        if self.empties and len(self.moves) == 2 and abs(offset - self.start) > 400:
            return []
        if self.kept_row is not None and self.kept_row not in drawn:
            drawn.insert(0, self.kept_row)
        for lost, made_anew in self.lost_node:
            if lost not in drawn:
                self._left |= self._came & {lost}
            elif not made_anew or lost not in self._left:
                self._came.add(lost)
                drawn.remove(lost)
        old = list(self._drawn(late))
        if self.reuses and late != offset and len(old) == len(drawn):
            return list(zip(drawn, old, itertools.repeat(late)))
        return [(n, n, offset) for n in drawn]

    def _build(self) -> Tree:
        offset = self._shown()
        if offset >= self.freezes_at and self._frozen is not None:
            return self._frozen
        nodes: dict[int, Node] = {}
        kids: list[int] = []
        specs = self._specs()
        ids: dict[int, int] = {}
        for at, (n, place, stands) in enumerate(specs):
            if self.reuses:
                node_id = 1000 + at
            else:
                node_id = ids[n] = self._ids.get(n) or next(self._next_id)
            y = LIST.y + self.tops[place] - int(stands)
            nodes[node_id] = Node(
                id=node_id,
                role=NodeRole.LIST_ITEM,
                states=frozenset(),
                bounds=Bounds(0, y, 380, self.tops[place + 1] - self.tops[place]),
                children=(),
                name=self.texts[n],
                position_in_set=place if self.places else None,
                size_of_set=len(self.texts) if self.places and self.total else None,
            )
            kids.append(node_id)
        if not self.reuses:
            self._ids = ids
        total = len(self.texts) if self.total else None
        height = self.tops[-1] if self.web else LIST.height
        top = LIST.y - int(offset) if self.web else LIST.y
        listed = Node(
            id=LIST_ID,
            role=NodeRole.LIST,
            states=frozenset(),
            bounds=Bounds(0, top, 400, height),
            children=tuple(kids),
            name="Contacts",
            size_of_set=total,
        )
        box = NodeRole.GENERIC_CONTAINER if self.web else NodeRole.SCROLL_VIEW
        above = [
            _plain(WINDOW_ID, NodeRole.WINDOW, VIEW, (BOX_ID, BELOW_ID)),
            _plain(BOX_ID, box, LIST, (LIST_ID,)),
            listed,
        ]
        if self.web:  # in a browser, which is a scroll view itself
            above[:1] = [
                _plain(WINDOW_ID, NodeRole.WINDOW, VIEW, (CHROME_ID,)),
                _plain(CHROME_ID, NodeRole.SCROLL_VIEW, VIEW, (PAGE_ID,)),
                _plain(PAGE_ID, NodeRole.ROOT_WEB_AREA, VIEW, (BOX_ID, BELOW_ID)),
            ]
        if self.sizeless:
            above.insert(0, _plain(APP_ID, NodeRole.APPLICATION, Bounds(0, 0, 0, 0), (WINDOW_ID,)))
        below = [_plain(BELOW_ID, NodeRole.BUTTON, Bounds(0, 220, 400, 80), ())]
        if self.scoped:
            above, below = [listed], []
        if self.gone:
            above = [_plain(WINDOW_ID, NodeRole.WINDOW, VIEW, ())]
            nodes, below = {}, []
        tree = build(*above, *nodes.values(), *below)
        self._frozen = tree
        return tree

    # -- the grant ----------------------------------------------------------

    def _spend(self, verb: Verb) -> None:
        if self.budget is None:
            return
        if self.budget < 1:
            raise RateLimited(int(verb), math.ceil(1000 * (1 - self.budget) / self.rate))
        self.budget -= 1

    def observe(self):
        self._spend(Verb.OBSERVE)
        self._view._size = (VIEW.width, VIEW.height + BAND)
        return SimpleNamespace(width=VIEW.width, height=VIEW.height + BAND)

    def observe_tree(self, *, accept_synthetic: bool = False) -> TreeObservation:
        self._spend(Verb.OBSERVE)
        tree = self._build()
        if self._last is None or dict(self._last.nodes) != dict(tree.nodes):
            self.version += 1
            self._last = tree
        return TreeObservation(self._last, self.version)

    def _ask_rows(self, node_id: int, first: int, count: int):
        assert node_id == LIST_ID and 1 <= count <= 4096
        self._spend(Verb.OBSERVE)
        self.asks.append((first, count))
        return self.hands(self, first, count) if self.hands else None

    def _judge(self, what: tuple) -> None:
        if self.refuses is not None:
            raise self.refuses
        if self.hand_at <= self.now < self.hand_at + HAND_S:
            self.log.append((self.now, "refused"))
            raise Preempted(int(Verb.ACTUATE_POINTER))
        self._spend(Verb.ACTUATE_POINTER)
        self.log.append((self.now, *what))

    def _move(self, x: int, y: int) -> None:
        self._judge(("move", x, y))
        self.at = (x, y)

    def _scroll(self, axis: Axis, value120: int) -> None:
        assert axis is Axis.VERTICAL and value120
        self._judge(("scroll", value120))
        x, y = self.at[0], self.at[1] - BAND // 2
        if not (LIST.y <= y < LIST.y + LIST.height and 0 <= x < LIST.width):
            # Only a web list's rows are drawn past the box they are seen in.
            assert self.web, "turned over the list"
            return
        if self.loses:
            self.loses -= 1
            return
        units = math.trunc(value120 / 120) * 120 if self.whole_notches else value120
        px = units * self.px_per_notch / 120
        if self.page_at_most:
            px = max(-LIST.height, min(px, LIST.height))
        if px:
            self.scroll_to(self.offset + px)
        if self.at_step:
            self.at_step(self)

    def actuate(self, action: Reveal, *, expected_epoch: int) -> None:
        assert isinstance(action, Reveal), "the walk clicks and types nothing"
        self._judge(("reveal", action.node_id))
        assert self._last is not None and expected_epoch <= self.version
        node = self._last.nodes[action.node_id]
        if self.stale or node.name != self._build().nodes[action.node_id].name:
            raise StaleEpoch(
                verb=Verb.ACTUATE_POINTER,
                node_id=node.id,
                expected_epoch=expected_epoch,
                current_epoch=self.version,
                retry_after_epoch=0,
            )
        if self.answers:
            assert node.bounds is not None
            above = LIST.y - node.bounds.y
            below = node.bounds.y + node.bounds.height - LIST.y - LIST.height
            if above > 0 or below > 0:
                self.scroll_to(self.offset + (below if below > 0 else -above))

    # -- what a test reads --------------------------------------------------

    def turns(self) -> list[int]:
        return [entry[2] for entry in self.log if entry[1] == "scroll"]

    def listed(self) -> Node:
        return self.observe_tree().tree[LIST_ID]


def _plain(node_id: int, role: NodeRole, bounds: Bounds | None, kids: tuple, name=None) -> Node:
    return Node(id=node_id, role=role, states=frozenset(), bounds=bounds, children=kids, name=name)


def build(*given: Node) -> Tree:
    """A tree of these nodes, the first the root, with its rows counted."""
    nodes = {node.id: node for node in given}
    parents = {child: node.id for node in given for child in node.children}
    order: list[Node] = []
    waiting = [given[0].id]
    while waiting:
        node = nodes[waiting.pop()]
        order.append(node)
        waiting.extend(reversed(node.children))
    _count_rows(nodes, order, parents)
    return Tree(
        nodes=nodes,
        order=tuple(order),
        parents=parents,
        root=nodes[given[0].id],
        accept_synthetic=False,
    )


def _handing(most: int = 4096, total: bool = True, upto: float = math.inf, size: int = 1000):
    """An app that hands over its rows, at most ``most`` at a time and none
    from ``upto`` on, in ``size`` bytes, and says how many there are, or not."""

    def hands(app: App, first: int, count: int):
        end = min(first + min(count, most), len(app.texts), max(first, upto))
        base = 0x80000001
        rows = [
            replace(
                _plain(base + at, NodeRole.LIST_ITEM, None, (), app.texts[place]),
                position_in_set=place,
            )
            for at, place in enumerate(range(first, end), 1)
        ]
        listed = _plain(base, NodeRole.LIST, None, tuple(row.id for row in rows))
        app.version += 1
        said = replace(listed, size_of_set=len(app.texts) if total else None)
        return build(said, *rows), app.version, size

    return hands


def _numbers(result) -> list[int]:
    return [int(row.text.split()[-1]) for row in result.rows]


def _is_back(app: App) -> bool:
    """To the pixel, as far as a tree's whole pixels tell."""
    return abs(app.offset - app.start) < 2


def _whole(app: App, result) -> None:
    """All the rows, once each, in order, and the list where it was."""
    assert [row.text for row in result.rows] == app.texts
    assert [row.index for row in result.rows] == list(range(len(app.texts)))
    assert result.missing == () and result.next is None and result.stopped is None
    assert result.put_back and _is_back(app)


# ---------------------------------------------------------------------------
# From the tree.
# ---------------------------------------------------------------------------


def test_rows_that_are_in_the_tree_are_taken_from_it_and_nothing_is_sent(monkeypatch) -> None:
    app = App(monkeypatch, texts=8, places=False)
    result = app.rows(app.listed())
    _whole(app, result)
    assert result.state is Completeness.COMPLETE and result.total == 8

    app = App(monkeypatch)
    result = app.rows(app.listed(), first=3, count=5)
    assert _numbers(result) == [3, 4, 5, 6, 7]
    assert result.state is Completeness.PARTIAL, "the list has more rows than these"
    assert (result.missing, result.next, result.stopped) == ((), 8, None)
    assert app.log == [], "all of it was in the tree"


def test_a_row_carries_what_an_act_on_it_needs(monkeypatch) -> None:
    app = App(monkeypatch)
    row = app.rows(app.listed(), count=1).rows[0]
    assert app.observe_tree().tree[row.node.id] is row.node
    assert row.epoch == app.version and row.nodes == (row.node,)


def test_without_the_pointer_no_wheel_is_turned(monkeypatch) -> None:
    app = App(monkeypatch, verbs=Verb.OBSERVE)
    result = app.rows(app.listed())
    assert app.log == [], "neither a move nor a scroll"
    assert result.state is Completeness.PARTIAL and result.stopped is Stopped.NO_POINTER
    assert _numbers(result) == list(range(12)) and result.total == 120
    assert result.missing == (Gap(12, 120),) and result.next == 12 and result.put_back


def test_without_the_pointer_a_list_nothing_is_known_of_is_partial(monkeypatch) -> None:
    app = App(monkeypatch, texts=8, places=False, total=False, verbs=Verb.OBSERVE)
    result = app.rows(app.listed())
    assert app.log == [] and len(result.rows) == 8
    assert result.state is Completeness.PARTIAL and result.missing == (Gap(None, None),)
    assert {row.index for row in result.rows} == {None}


# ---------------------------------------------------------------------------
# From the app itself (P2.5.7).
# ---------------------------------------------------------------------------


def test_rows_that_are_not_drawn_come_from_the_app_with_observe_alone(monkeypatch) -> None:
    app = App(monkeypatch, 10_000, verbs=Verb.OBSERVE, hands=_handing())
    result = app.rows(app.listed(), first=7000, count=200)
    assert [row.text for row in result.rows] == [f"Row {n}" for n in range(7000, 7200)]
    assert [row.index for row in result.rows] == list(range(7000, 7200))
    assert app.asks == [(7000, 200)] and app.log == [], "one ask, and no act"
    assert (result.missing, result.next, result.stopped) == ((), 7200, None)
    assert result.total == 10_000 and result.state is Completeness.PARTIAL and result.put_back
    for row in result.rows:
        assert not row.drawn and row.node.bounds is None and row.epoch == app.version
        assert row.node.id not in app.observe_tree().tree, "nothing in the view to act on"


def test_rows_that_are_drawn_are_not_asked_for(monkeypatch) -> None:
    app = App(monkeypatch, hands=_handing())
    assert _numbers(app.rows(app.listed(), first=3, count=5)) == [3, 4, 5, 6, 7]
    assert app.asks == []

    # The rows in the tree are 48 to 61: what is around them is asked for, and
    # the row at each seam once more.
    app = App(monkeypatch, start=1000, hands=_handing())
    result = app.rows(app.listed())
    assert _numbers(result) == list(range(120)) and result.state is Completeness.COMPLETE
    assert app.asks == [(0, 49), (61, 59)] and app.log == []
    assert [row.index for row in result.rows if row.drawn] == list(range(48, 62))
    assert all((row.node.bounds is not None) is row.drawn for row in result.rows)


def test_an_app_that_hands_over_less_is_asked_again_from_where_it_stopped(monkeypatch) -> None:
    app = App(monkeypatch, 1000, hands=_handing(most=30))
    result = app.rows(app.listed(), first=500, count=100)
    assert _numbers(result) == list(range(500, 600)) and result.missing == ()
    assert app.asks == [(500, 100), (529, 71), (558, 42), (587, 13)] and app.log == []

    # One at a time: the row at the seam is all that comes, so the next is
    # asked for alone.
    app = App(monkeypatch, 1000, hands=_handing(most=1))
    result = app.rows(app.listed(), first=500, count=3)
    assert _numbers(result) == [500, 501, 502] and app.log == []
    assert app.asks == [(500, 3), (500, 3), (501, 2), (501, 2), (502, 1)]


def _shifted(app: App, by: int) -> None:
    """Rows are put in at the top, and as many go at the end."""
    app.texts = [f"New {n}" for n in range(by)] + app.texts[:-by]


@pytest.mark.parametrize("places", [True, False])
def test_a_list_that_changes_between_two_answers_is_never_read_as_whole(
    monkeypatch, places
) -> None:
    # A row twice and another not at all is what joining by place alone gives.
    def hands(app: App, first: int, count: int):
        if len(app.asks) == 2:
            _shifted(app, 1)
        return _handing(most=50)(app, first, count)

    app = App(monkeypatch, places=places, hands=hands)
    result = app.rows(app.listed())
    assert result.stopped is Stopped.CHANGED and result.state is Completeness.PARTIAL
    assert _numbers(result) == list(range(len(result.rows))) and result.rows
    assert result.missing == (Gap(len(result.rows), 120),) and app.log == []


def test_a_list_that_changed_since_its_tree_is_not_joined_to_it(monkeypatch) -> None:
    for start in (0, 1000):  # the app's rows come after the tree's, or before
        app = App(monkeypatch, start=start)

        def hands(app: App, first: int, count: int):
            if len(app.asks) == 1:
                _shifted(app, 1)
            return _handing()(app, first, count)

        app.hands = hands
        result = app.rows(app.listed())
        assert result.stopped is Stopped.CHANGED and result.state is Completeness.PARTIAL
        assert all(row.drawn for row in result.rows) and result.missing


def test_a_list_that_only_grows_is_read_on(monkeypatch) -> None:
    def hands(app: App, first: int, count: int):
        app.texts = [*app.texts, f"Row {len(app.texts)}"]
        return _handing(most=50)(app, first, count)

    app = App(monkeypatch, hands=hands)
    result = app.rows(app.listed(), count=120)
    assert _numbers(result) == list(range(120)) and result.stopped is None
    assert result.total == 120 + len(app.asks)


def test_what_one_read_takes_from_an_app_has_a_bound(monkeypatch) -> None:
    # One row an answer, and each as large as a tree may be.
    app = App(monkeypatch, 1000, hands=_handing(most=1, size=MAX_TREE_BYTES))
    result = app.rows(app.listed(), first=500, count=200)
    assert len(app.asks) == 1 and _numbers(result) == [500]
    assert (result.stopped, result.next) == (Stopped.FULL, 501)

    app = App(monkeypatch, 100_000, hands=_handing())
    listed = app.listed()
    result = app.rows(listed, count=100_000)
    assert result.stopped is Stopped.FULL and MAX_TREE_NODES - 100 < result.next < 70_000
    rest = app.rows(listed, first=result.next, count=100_000)
    assert len(result.rows) + len(rest.rows) == 100_000 and rest.next is None


def test_a_long_list_is_asked_for_in_parts_the_wire_can_carry(monkeypatch) -> None:
    app = App(monkeypatch, 10_000, hands=_handing())
    result = app.rows(app.listed(), count=10_000)
    assert len(result.rows) == 10_000 and result.state is Completeness.COMPLETE
    assert app.asks == [(11, 4096), (4106, 4096), (8201, 1799)]


def test_a_list_whose_rows_give_no_place_is_read_from_the_app_alone(monkeypatch) -> None:
    # Nothing says where the rows in the tree belong, and the app's own do.
    app = App(monkeypatch, places=False, total=False, start=1000, hands=_handing(total=False))
    result = app.rows(app.listed())
    assert [row.index for row in result.rows] == list(range(120)) and app.log == []
    assert not any(row.drawn for row in result.rows)
    assert result.state is Completeness.UNKNOWN and result.total is None, "nobody gave a total"
    assert app.asks == [(0, 200), (119, 81), (120, 80)], "the last finds the end"


def test_an_app_that_cannot_be_asked_is_walked(monkeypatch) -> None:
    app = App(monkeypatch)
    _whole(app, app.rows(app.listed()))
    assert app.asks == [(11, 109)] and app.turns(), "asked once, and then the wheel"


def test_the_trees_rows_are_kept_when_there_is_no_time_to_ask(monkeypatch) -> None:
    app = App(monkeypatch, places=False)
    result = app.rows(app.listed(), timeout=0.3)
    assert result.stopped is Stopped.TIMEOUT and app.asks == [] and len(result.rows) > 10


@pytest.mark.parametrize("places", [True, False])
def test_what_an_app_does_not_hand_over_is_walked_for(monkeypatch, places) -> None:
    app = App(monkeypatch, 200, places=places, hands=_handing(upto=100))
    result = app.rows(app.listed())
    _whole(app, result)
    assert result.state is Completeness.COMPLETE and app.turns()
    # With no places the app's rows cannot be joined to what the wheel shows.
    assert any(not row.drawn for row in result.rows) is places


def test_the_apps_later_word_on_how_long_the_list_is_counts(monkeypatch) -> None:
    app = App(monkeypatch, 400, hands=_handing())
    listed = app.listed()
    observe = app.observe_tree

    def then(app: App, first: int, count: int):
        app.texts = [f"Row {n}" for n in range(to)]
        return _handing()(app, first, count)

    for to in (300, 350):
        app.hands = then
        tree = observe()
        app.observe_tree = lambda tree=tree, **_: tree  # the app has not drawn since
        result = app.rows(listed, first=200, count=200)
        assert _numbers(result) == list(range(200, to)) and result.total == to
        assert result.missing == () and result.next is None and app.log == []


@pytest.mark.parametrize("error", [RowsTimedOut, RowsBusy, RowsFailed])
def test_an_app_that_does_not_answer_is_an_error_and_not_a_walk(monkeypatch, error) -> None:
    def hands(app: App, first: int, count: int):
        raise error(node_id=LIST_ID, first=first, count=count)

    app = App(monkeypatch, hands=hands)
    with pytest.raises(error) as caught:
        app.rows(app.listed())
    assert (caught.value.node_id, caught.value.first, caught.value.count) == (LIST_ID, 11, 109)
    assert app.log == [] and len(app.asks) == 1


def test_asking_over_the_rate_is_waited_for_and_ends_in_time(monkeypatch) -> None:
    app = App(monkeypatch, 1000, budget=2.0, rate=2.0, hands=_handing(most=100))
    result = app.rows(app.listed(), count=1000)
    assert len(result.rows) == 1000 and app.log == []

    app = App(monkeypatch, 1000, budget=2.0, rate=2.0, hands=_handing(most=10))
    result = app.rows(app.listed(), count=1000, timeout=10.0)
    assert result.stopped is Stopped.TIMEOUT and app.log == [] and app.now < 11
    read = len(result.rows)
    assert _numbers(result) == list(range(read)) and result.missing == (Gap(read, 1000),)


def test_find_row_asks_for_nothing(monkeypatch) -> None:
    # A row is looked for to act on it, and for that it has to be on screen.
    app = App(monkeypatch, hands=_handing())
    found = app.find_row(app.listed(), "Row 47")
    assert found.row.index == 47 and found.row.drawn and app.asks == [] and app.turns()


# ---------------------------------------------------------------------------
# The walk.
# ---------------------------------------------------------------------------

LISTS = {
    "gtk": {"glide": 0.2},
    "gtk without totals": {"places": False, "total": False, "glide": 0.2},
    "web": {"web": True, "page_at_most": True, "loses": 1, "over": 6},
    "web, reused": {
        "web": True,
        "page_at_most": True,
        "over": 6,
        "reuses": True,
        "late_places": 0.4,
    },
    "chromium": {"web": True, "sizeless": True, "over": 6, "reuses": True, "late_places": 0.2},
    "web, silent": {"web": True, "places": False, "total": False, "page_at_most": True},
    "a table's count alone": {"places": False},
}


@pytest.mark.parametrize("start", [0, 1000, 2200])
@pytest.mark.parametrize("kind", LISTS)
def test_every_row_is_read_and_the_list_is_put_back(monkeypatch, kind, start) -> None:
    app = App(monkeypatch, start=start, **LISTS[kind])
    result = app.rows(app.listed())
    _whole(app, result)
    known = app.total
    assert result.state is (Completeness.COMPLETE if known else Completeness.UNKNOWN)
    assert result.total == (120 if known else None)


@pytest.mark.parametrize("px_per_notch", [7, 53, 190, 390, 1000])
@pytest.mark.parametrize("places", [True, False])
@pytest.mark.parametrize("heights", [[20], [31], [15, 40, 22], [90, 60], [250]])
def test_steps_fit_the_rows_and_the_wheel(monkeypatch, px_per_notch, places, heights) -> None:
    app = App(monkeypatch, 40, places=places, px_per_notch=px_per_notch, heights=heights)
    _whole(app, app.rows(app.listed()))


def test_a_wheel_that_gets_faster_passes_rows_and_is_gone_back_for(monkeypatch) -> None:
    def faster(app: App) -> None:
        app.px_per_notch = 400 if len(app.moves) in (4, 9) else 77

    for places in (True, False):
        app = App(monkeypatch, places=places, at_step=faster)
        _whole(app, app.rows(app.listed()))


def test_a_page_of_the_list_and_where_the_next_begins(monkeypatch) -> None:
    app = App(monkeypatch)
    read, first = [], 0
    while first is not None:
        page = app.rows(app.listed(), first=first, count=50)
        assert page.missing == () and page.stopped is None and page.put_back
        assert page.state is Completeness.PARTIAL, "none of them is the whole list"
        read += _numbers(page)
        first = page.next
    assert read == list(range(120))


def test_a_page_past_the_end_is_empty_and_not_complete(monkeypatch) -> None:
    app = App(monkeypatch)
    result = app.rows(app.listed(), first=500)
    assert result.rows == () and result.missing == () and result.next is None
    assert result.state is Completeness.PARTIAL


@pytest.mark.parametrize(("page_at_most", "most"), [(False, 12), (True, 700)])
def test_a_far_page_is_gone_to_and_not_walked_to(monkeypatch, page_at_most, most) -> None:
    app = App(monkeypatch, 10_000, page_at_most=page_at_most, glide=0.1)
    result = app.rows(app.listed(), first=3000, count=40)
    assert _numbers(result) == list(range(3000, 3040)) and result.put_back
    assert result.missing == () and result.next == 3040
    assert len(app.turns()) <= most
    assert _is_back(app)


def test_rows_that_left_the_tree_after_a_long_scroll_come_back(monkeypatch) -> None:
    app = App(monkeypatch, 1000, empties=True, px_per_notch=500)
    result = app.rows(app.listed(), first=700, count=20)
    assert _numbers(result) == list(range(700, 720)) and result.put_back


def test_an_app_that_counts_whole_notches_says_that_it_is_not_back(monkeypatch) -> None:
    app = App(monkeypatch, whole_notches=True, start=1003)
    result = app.rows(app.listed())
    assert _numbers(result) == list(range(120)) and result.state is Completeness.COMPLETE
    assert result.put_back is _is_back(app)


def test_the_wheel_stays_in_the_granted_node(monkeypatch) -> None:
    app = App(monkeypatch, scoped=True)
    # Under a `node:` grant nothing says where the surface is in the view.
    monkeypatch.setattr("test_rows.BAND", 0)
    result = app.rows(app.listed())
    assert _numbers(result) == list(range(120))


# ---------------------------------------------------------------------------
# A hole is named, never hidden.
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("total", [True, False])
@pytest.mark.parametrize("places", [True, False])
@pytest.mark.parametrize("freezes_at", [1, 200, 700, 1500])
def test_a_tree_that_stops_following_is_partial(monkeypatch, places, total, freezes_at) -> None:
    app = App(monkeypatch, places=places, total=total, freezes_at=freezes_at)
    result = app.rows(app.listed())
    assert result.state is Completeness.PARTIAL
    assert result.stopped is Stopped.NOT_FOLLOWED
    assert len(result.rows) < 120 and result.missing
    assert _numbers(result) == list(range(len(result.rows)))
    assert _is_back(app), "what was turned is turned back, whatever the tree says"


def test_a_row_whose_node_was_lost_is_gone_back_for(monkeypatch) -> None:
    app = App(monkeypatch, lost_node=[(60, True)])
    _whole(app, app.rows(app.listed()))


def test_a_row_that_is_never_in_the_tree_is_a_named_gap(monkeypatch) -> None:
    app = App(monkeypatch, lost_node=[(60, False)])
    result = app.rows(app.listed())
    assert result.state is Completeness.PARTIAL and result.put_back
    assert result.missing == (Gap(60, 61),) and result.next == 60
    assert _numbers(result) == [n for n in range(120) if n != 60], "the others are read"

    app = App(monkeypatch, lost_node=[(n, False) for n in range(20, 120, 9)])
    result = app.rows(app.listed())
    assert result.stopped is Stopped.NOT_JOINED and result.state is Completeness.PARTIAL
    read, missing = set(_numbers(result)), set()
    for gap in result.missing:
        missing |= set(range(gap.first, gap.end))
    assert read | missing == set(range(120)) and not read & missing


def test_rows_that_cannot_be_told_apart_are_not_joined(monkeypatch) -> None:
    app = App(monkeypatch, ["Row"] * 120, places=False, total=False, reuses=True)
    result = app.rows(app.listed())
    assert result.state is Completeness.PARTIAL and result.missing
    assert result.stopped in (Stopped.NOT_JOINED, Stopped.NOT_FOLLOWED)


def test_rows_of_one_text_are_told_apart_by_their_elements(monkeypatch) -> None:
    app = App(monkeypatch, ["Row"] * 120, places=False, total=False)
    result = app.rows(app.listed())
    assert len(result.rows) == 120 and result.state is Completeness.UNKNOWN


def test_elements_that_are_handed_on_only_once_the_list_moved_are_no_hindrance(monkeypatch) -> None:
    # The first turn only draws more rows, and every row keeps its element. The
    # next ones give each element to another row.
    app = App(monkeypatch, places=False, total=False, reuses=True, over=6)
    _whole(app, app.rows(app.listed()))


@pytest.mark.parametrize("reuses", [True, False])
@pytest.mark.parametrize("px_per_notch", [102, 150, 190, 240])
def test_no_row_is_lost_silently_among_equal_ones(monkeypatch, px_per_notch, reuses) -> None:
    # The first turn, by a wheel nothing is known of, can pass some of them.
    for at, equal, heights in itertools.product(range(3, 12), (2, 5), ([20], [90, 60])):
        names = [f"Row {n}" for n in range(40)]
        app = App(
            monkeypatch,
            names[:at] + ["OK"] * equal + names[at:],
            places=False,
            total=False,
            over=0,
            heights=heights,
            px_per_notch=px_per_notch,
            reuses=reuses,
        )
        result = app.rows(app.listed())
        whole = [row.text for row in result.rows] == app.texts
        assert whole or result.state is Completeness.PARTIAL, (at, equal, heights)


def test_a_far_page_of_a_list_without_places_is_walked_to(monkeypatch) -> None:
    # A row far down says what the first one does: a jump would take it for it.
    names = [f"Row {n}" for n in range(30)]
    names[3] = "Row 0"
    app = App(monkeypatch, names, places=False, heights=[250], px_per_notch=20, web=True, over=0)
    result = app.rows(app.listed(), first=4, count=3, timeout=600.0)
    assert [row.text for row in result.rows] == names[4:7]
    assert result.put_back and _is_back(app)


def test_one_row_that_repeats_is_no_overlap(monkeypatch) -> None:
    # The wheel passes 30 rows, and the first row then shown has the text of
    # the last one read: joined there, 29 rows would be missing without a word.
    texts = [f"Row {n}" for n in range(120)]

    def faster(app: App) -> None:
        app.px_per_notch = 300 if len(app.moves) == 3 else 77

    for at in range(20, 40):
        for other in range(at + 12, at + 30):
            twice = [*texts]
            twice[other] = twice[at]
            app = App(monkeypatch, twice, places=False, total=False, at_step=faster)
            result = app.rows(app.listed(), count=60)
            read = [row.text for row in result.rows]
            assert read == twice[: len(read)], (at, other)
        if at > 24:
            break


def test_a_row_kept_from_far_away_is_not_the_next_one(monkeypatch) -> None:
    app = App(monkeypatch, places=False, total=False, kept_row=0)
    result = app.rows(app.listed())
    _whole(app, result)


def test_a_place_that_shows_another_row_ends_the_read(monkeypatch) -> None:
    def inserted(app: App) -> None:
        if len(app.moves) == 5:
            app.texts.insert(0, "Row 999")
            app.tops.append(app.tops[-1] + 20)

    app = App(monkeypatch, at_step=inserted)
    result = app.rows(app.listed())
    assert result.stopped is Stopped.CHANGED and result.state is Completeness.PARTIAL
    assert result.missing and result.rows


def test_a_list_that_goes_away_gives_what_was_read(monkeypatch) -> None:
    def closes(app: App) -> None:
        app.gone = len(app.moves) == 4

    app = App(monkeypatch, at_step=closes)
    result = app.rows(app.listed())
    assert result.stopped is Stopped.GONE and _numbers(result) == list(range(len(result.rows)))
    assert result.state is Completeness.PARTIAL and not result.put_back
    assert len(app.turns()) == 3, "and nothing is turned over what took its place"


def test_the_timeout_ends_the_read_and_the_list_is_still_put_back(monkeypatch) -> None:
    app = App(monkeypatch)
    result = app.rows(app.listed(), timeout=3.0)
    assert result.stopped is Stopped.TIMEOUT and result.state is Completeness.PARTIAL
    assert 12 < len(result.rows) < 120 and result.missing == (Gap(len(result.rows), 120),)
    assert result.put_back and _is_back(app)
    rest = app.rows(app.listed(), first=result.next)
    assert _numbers(result) + _numbers(rest) == list(range(120))


@pytest.mark.parametrize("freezes_at", [200, 600])
def test_an_end_that_was_not_tried_to_its_end_is_none(monkeypatch, freezes_at) -> None:
    # The tree stops following with a row standing whole at the edge, which
    # looks like the end. The read ends while that is being tried.
    ends = set()
    for tenth in range(20, 200):
        how = {"timeout": tenth / 10}, {"hand_at": tenth / 10}
        for call, app_does in ((how[0], {}), ({}, how[1])):
            app = App(
                monkeypatch,
                places=False,
                total=False,
                over=0,
                px_per_notch=20,
                freezes_at=freezes_at,
                **app_does,
            )
            result = app.rows(app.listed(), **call)
            assert result.state is Completeness.PARTIAL and result.missing and result.stopped
            assert not result.put_back or _is_back(app)
            ends.add(result.stopped)
    assert ends == {Stopped.TIMEOUT, Stopped.PHYSICAL_INPUT, Stopped.NOT_FOLLOWED}


def test_a_top_that_was_not_tried_to_its_end_numbers_no_row(monkeypatch) -> None:
    class Up(App):
        def _build(self) -> Tree:
            if self._frozen is not None and self.offset <= 700:
                return self._frozen
            return super()._build()

    for tenth in range(20, 150):
        app = Up(monkeypatch, places=False, total=False, over=0, px_per_notch=20, start=1100)
        result = app.rows(app.listed(), timeout=tenth / 10)
        assert {row.index for row in result.rows} == {None}, tenth
        assert result.missing == (Gap(None, None),)


def test_rows_that_just_fill_the_list_and_never_move_may_not_be_all(monkeypatch) -> None:
    app = App(monkeypatch, places=False, total=False, over=0, freezes_at=0)
    result = app.rows(app.listed())
    assert len(result.rows) == 10 and result.state is Completeness.PARTIAL
    assert result.stopped is Stopped.NOT_FOLLOWED and not result.put_back


def test_a_way_back_of_any_length_is_a_wheel_turn_the_wire_can_carry(monkeypatch) -> None:
    app = App(monkeypatch)
    real = app._build

    def far_off() -> Tree:
        tree = real()
        if not app.turns() or app.turns()[-1] > 0 or app.offset >= 60:
            return tree
        rows = [
            replace(node, bounds=Bounds(0, 2_000_000_000 + 20 * (node.position_in_set or 0), 9, 20))
            if (node.position_in_set or 0) >= 6
            else node
            for node in tree
        ]
        return build(*rows)

    monkeypatch.setattr(app, "_build", far_off)
    result = app.rows(app.listed())
    assert _numbers(result) == list(range(120)) and not result.put_back
    assert max(map(abs, app.turns())) <= 1000 * 120


def test_a_list_out_of_view_is_not_turned(monkeypatch) -> None:
    app = App(monkeypatch)
    listed = app.listed()
    monkeypatch.setattr("test_rows.LIST", Bounds(0, 400, 400, 200))
    result = app.rows(listed)
    assert result.stopped is Stopped.OUT_OF_VIEW and app.log == []
    assert result.state is Completeness.PARTIAL


# ---------------------------------------------------------------------------
# The person.
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("hand_at", [1.0 + tenth / 10 for tenth in range(40)])
def test_a_hand_on_the_input_ends_the_read_with_what_it_has(monkeypatch, hand_at) -> None:
    # One touch, at any moment of a step, also between two turns of the wheel.
    app = App(monkeypatch, glide=0.3, hand_at=hand_at)
    result = app.rows(app.listed())
    assert result.stopped is Stopped.PHYSICAL_INPUT
    assert result.state is Completeness.PARTIAL and result.missing
    assert _numbers(result) == list(range(len(result.rows))) and result.rows
    assert not result.put_back
    assert app.log[-1][1] == "refused", "nothing is sent after it, not even to put it back"
    assert app.log[-1][0] < hand_at + HAND_S


@pytest.mark.parametrize("budget", [None, 2.0])
def test_nothing_is_sent_after_a_hand_also_when_all_was_read(monkeypatch, budget) -> None:
    told = set()
    for tenth in range(10, 330 if budget is None else 800):
        how = {} if budget is None else {"budget": budget, "rate": budget}
        app = App(monkeypatch, 30, places=False, total=False, hand_at=tenth / 10, **how)
        result = app.rows(app.listed(), timeout=300.0)
        refused = [at for at, entry in enumerate(app.log) if entry[1] == "refused"]
        if refused:
            assert refused == [len(app.log) - 1], tenth
            assert result.stopped is Stopped.PHYSICAL_INPUT
            assert result.put_back == (not app.turns())
            told.add(result.state)
    assert told == {Completeness.PARTIAL, Completeness.UNKNOWN}


@pytest.mark.parametrize("reads_in", [0.1, 0.2, 0.3])
def test_a_hand_is_seen_while_a_tree_takes_long_to_read(monkeypatch, reads_in) -> None:
    class Slow(App):
        def observe_tree(self, **how):
            obs = super().observe_tree(**how)
            self.now += reads_in
            return obs

    for tenth in range(20, 70):
        app = Slow(monkeypatch, glide=0.3, hand_at=tenth / 10)
        result = app.rows(app.listed(), timeout=300.0)
        assert result.stopped is Stopped.PHYSICAL_INPUT, tenth


def test_a_hand_while_the_list_is_put_back_leaves_it(monkeypatch) -> None:
    quiet = App(monkeypatch)
    quiet.rows(quiet.listed())
    back = next(at for at, what, *value in quiet.log if what == "scroll" and value[0] < 0)
    app = App(monkeypatch, hand_at=back + 0.01)
    result = app.rows(app.listed())
    assert result.stopped is Stopped.PHYSICAL_INPUT and not result.put_back
    assert _numbers(result) == list(range(120)) and result.state is Completeness.COMPLETE


def test_another_refusal_is_raised(monkeypatch) -> None:
    app = App(monkeypatch, refuses=Revoked(int(Verb.ACTUATE_POINTER)))
    with pytest.raises(Revoked):
        app.rows(app.listed())


@pytest.mark.parametrize("rate", [2.0, 20.0])
def test_a_use_over_the_rate_is_waited_for(monkeypatch, rate) -> None:
    app = App(monkeypatch, budget=rate, rate=rate)
    _whole(app, app.rows(app.listed(), timeout=300.0))


# ---------------------------------------------------------------------------
# One row.
# ---------------------------------------------------------------------------


def test_find_row_reads_no_further_than_the_match(monkeypatch) -> None:
    app = App(monkeypatch)
    found = app.find_row(app.listed(), "Row 47")
    assert found.row is not None and (found.row.index, found.row.text) == (47, "Row 47")
    assert 47 <= len(found.read.rows) < 65 and found.read.missing == ()
    assert found.read.state is Completeness.PARTIAL and found.read.put_back
    assert _is_back(app)

    app = App(monkeypatch)
    assert app.find_row(app.listed(), lambda row: row.text.endswith(" 5")).row.index == 5
    assert app.log == [], "it was in the tree"


def test_find_row_leaves_the_match_in_the_tree_when_asked_to(monkeypatch) -> None:
    app = App(monkeypatch)
    found = app.find_row(app.listed(), "Row 90", put_back=False)
    assert app.observe_tree().tree[found.row.node.id].name == "Row 90"
    assert found.row.epoch == app.version and not found.read.put_back


@pytest.mark.parametrize("start", [0, 1100])
def test_find_row_leaves_the_match_in_the_tree_from_any_start(monkeypatch, start) -> None:
    # Which row is the 20th is known only at the top, with the match passed.
    for wanted in range(25, 110, 5):
        app = App(monkeypatch, places=False, total=False, start=start)
        found = app.find_row(app.listed(), f"Row {wanted}", first=20, put_back=False)
        assert found.row.index == wanted
        assert app.observe_tree().tree[found.row.node.id].name == f"Row {wanted}"


@pytest.mark.parametrize(
    "how",
    [
        {"over": 2},
        {"over": 6, "reuses": True},
        {"over": 6, "places": False, "total": False},
        # A box that shows half of what is drawn, and all the rest is below it:
        # its edge is where the middle of the rows is.
        {"over": (0, 9), "answers": True},
        {"over": (0, 9), "answers": True, "reuses": True, "late_places": 0.4},
        {"over": (0, 9), "answers": True, "places": False, "total": False},
    ],
)
def test_find_row_leaves_the_match_where_a_click_lands_on_it(monkeypatch, how) -> None:
    # The tree has rows that are past the edge of the box, and nothing in it
    # says where that edge is: a click there lands on the button below.
    for start, wanted in itertools.product((0, 37, 2200), range(0, 120, 7)):
        app = App(monkeypatch, web=True, start=start, **how)
        found = app.find_row(app.listed(), f"Row {wanted}", put_back=False)
        node = app.observe_tree().tree[found.row.node.id]
        assert node.name == f"Row {wanted}" and found.read.stopped is None
        assert LIST.y <= node.bounds.center[1] < LIST.y + LIST.height, (start, wanted)


def test_find_row_says_when_the_match_could_not_be_brought_into_view(monkeypatch) -> None:
    app = App(monkeypatch, web=True, over=6, start=600, freezes_at=0)
    found = app.find_row(app.listed(), "Row 44", put_back=False)
    assert found.row.text == "Row 44" and found.read.stopped is Stopped.NOT_FOLLOWED
    app = App(monkeypatch, web=True, over=6, start=600, hand_at=0.4)
    found = app.find_row(app.listed(), "Row 44", put_back=False)
    assert found.row.text == "Row 44" and found.read.stopped is Stopped.PHYSICAL_INPUT


def test_find_row_says_when_the_match_changed_as_the_app_was_asked_for_it(monkeypatch) -> None:
    app = App(monkeypatch, web=True, over=6, start=600, stale=True)
    found = app.find_row(app.listed(), "Row 44", put_back=False)
    assert found.row.text == "Row 44" and found.read.stopped is Stopped.CHANGED


def test_the_app_is_asked_only_where_the_tree_does_not_say_what_is_seen(monkeypatch) -> None:
    for how, asked in (({"web": True, "over": 6}, 1), ({}, 0)):
        app = App(monkeypatch, start=600, **how)
        found = app.find_row(app.listed(), "Row 90", put_back=False)
        assert found.read.stopped is None
        assert [entry[1] for entry in app.log].count("reveal") == asked
    app = App(monkeypatch, web=True, over=6, start=600, answers=True)
    app.find_row(app.listed(), "Row 44")
    assert "reveal" not in {entry[1] for entry in app.log}, "it was put back"


def test_a_match_is_given_the_index_and_each_row_once(monkeypatch) -> None:
    app = App(monkeypatch, 8, places=False)
    assert app.find_row(app.listed(), lambda row: row.index == 5).row.text == "Row 5"
    for start in (0, 1100):
        app = App(monkeypatch, places=False, total=False, start=start)
        assert app.find_row(app.listed(), lambda row: row.index == 50).row.text == "Row 50"
    app, given = App(monkeypatch), []
    app.find_row(app.listed(), lambda row: given.append(row.index))
    assert given == list(range(120))


def test_find_row_puts_the_list_back_when_nothing_matched(monkeypatch) -> None:
    app = App(monkeypatch)
    found = app.find_row(app.listed(), "Row 500", put_back=False)
    assert found.row is None and found.read.state is Completeness.COMPLETE
    assert found.read.put_back and _is_back(app)


def test_a_first_turn_that_the_top_cut_short_does_not_set_the_pace(monkeypatch) -> None:
    # It moves the rows by 37 pixels where 77 were turned, and a row that is
    # 12 rows off was then passed by 13, down and up again until the timeout.
    app = App(monkeypatch, web=True, over=(0, 9), start=37)
    found = app.find_row(app.listed(), "Row 21")
    assert found.row.index == 21 and found.read.put_back and _is_back(app)
    assert len(app.turns()) < 15


@pytest.mark.parametrize("whole_notches", [False, True])
def test_a_long_move_from_tall_rows_to_low_ones_keeps_the_pace(monkeypatch, whole_notches) -> None:
    # A count of rows times the tall ones' height is ten times too far here, and
    # with a pace learned from that each turn was too small to move the list.
    heights = [200] * 10 + [20] * 290
    app = App(monkeypatch, 300, heights=heights, start=1800, whole_notches=whole_notches)
    found = app.find_row(app.listed(), "Row 150")
    assert found.row.index == 150 and found.read.put_back and _is_back(app)
    assert len(app.turns()) < 60


def test_find_row_from_the_middle_of_a_list_without_places(monkeypatch) -> None:
    for wanted in (3, 60, 110):
        app = App(monkeypatch, places=False, total=False, start=1100)
        found = app.find_row(app.listed(), f"Row {wanted}")
        assert found.row is not None and found.row.text == f"Row {wanted}"
        assert found.read.put_back and _is_back(app)
    app = App(monkeypatch, places=False, total=False, start=1100)
    assert app.find_row(app.listed(), lambda row: True, first=20).row.index == 20


# ---------------------------------------------------------------------------
# Windows, one at a time.
# ---------------------------------------------------------------------------


def _item(node_id: int, y: int, name=None, kids=(), **how) -> Node:
    return Node(
        id=node_id,
        role=NodeRole.LIST_ITEM,
        states=frozenset(),
        bounds=Bounds(how.get("x", 0), y, how.get("width", 100), 20),
        children=kids,
        name=name,
    )


def _look(rows: list[Node], others: tuple[Node, ...] = (), first: tuple[int, ...] = ()):
    kids = tuple(node.id for node in rows) + first
    listed = Node(
        id=2,
        role=NodeRole.LIST,
        states=frozenset(),
        bounds=Bounds(0, 0, 100, 400),
        children=kids,
    )
    window = _plain(1, NodeRole.WINDOW, Bounds(0, 0, 400, 400), (2,))
    tree = build(window, listed, *rows, *others)
    return listwalk._look(tree, 1, tree[2], None)


def test_room_for_a_row_is_a_break_and_a_heading_is_not() -> None:
    rows = [_item(10, 0, "a"), _item(11, 20, "b"), _item(12, 70, "c"), _item(13, 90, "d")]
    assert len(_look(rows).run) == 2
    heading = _plain(20, NodeRole.HEADING, Bounds(0, 42, 100, 26), (), "C")
    assert len(_look(rows, (heading,), (20,)).run) == 4


def test_many_rows_are_compared_in_time() -> None:
    # Both once took a time that grew with the square of the rows.
    began = time.perf_counter()
    apart = _look([_item(10 + n, 50 * n, f"Row {n}") for n in range(6000)])
    assert len(apart.run) == 1
    window = _look([_item(10 + n, 20 * n, f"Row {n}") for n in range(6000)])
    seen = dict(enumerate(window.run))
    asked = []
    assert listwalk._fits(seen, window, range(6000), 3, lambda: asked.append(1)) == [0]
    assert len(asked) == 6000, "whether to go on, between any two places"
    assert time.perf_counter() - began < 5


def test_a_window_that_makes_no_sense_is_not_sound() -> None:
    assert _look([_item(10, 0, "a"), _item(11, 20, "b")]).sound
    assert not _look([_item(10, 0, "a"), _item(11, 5, "b")]).sound
    assert not _look([_item(10, 0, "a"), _plain(11, NodeRole.LIST_ITEM, None, (), "b")]).sound
    assert _look([_item(10, 0, "a", width=50), _item(11, 0, "b", x=50, width=50)]).sound
    assert not _look([]).sound


def test_a_row_says_its_name_or_what_is_written_in_it() -> None:
    label = Node(
        id=30,
        role=NodeRole.LABEL,
        states=frozenset(),
        bounds=None,
        children=(),
        name="Row 7053",
        value="Row 35",  # what the label said before
    )
    (cell,) = _look([_item(10, 0, None, (30,))], (label,)).cells
    assert cell.says == ("Row 7053",)
    (cell,) = _look([_item(10, 0, "Row 9", (30,))], (label,)).cells
    assert cell.says == ("Row 9",)


def test_cells_that_say_the_same_are_all_said_and_a_label_is_not_said_twice() -> None:
    cells = [
        _plain(30 + n, NodeRole.CELL, None, (), said) for n, said in enumerate(("Apples", "2", "2"))
    ]
    button = _plain(40, NodeRole.BUTTON, None, (41,), "Delete")
    label = _plain(41, NodeRole.LABEL, None, (), "Delete")
    (cell,) = _look([_item(10, 0, None, (30, 31, 32, 40))], (*cells, button, label)).cells
    assert cell.says == ("Apples", "2", "2", "Delete")


def test_a_list_in_a_list_keeps_its_own_rows() -> None:
    inner = Node(
        id=30,
        role=NodeRole.LIST,
        states=frozenset(),
        bounds=Bounds(0, 0, 100, 20),
        children=(31,),
    )
    window = _look([_item(10, 0, "a", (30,)), _item(11, 20, "b")], (inner, _item(31, 0, "x")))
    assert [cell.node.id for cell in window.cells] == [10, 11]


def test_a_list_laid_out_sideways_is_never_taken_for_whole(monkeypatch) -> None:
    app = App(monkeypatch, 6, places=False, total=False)
    real = app._build

    def sideways() -> Tree:
        tree = real()
        nodes = [
            node
            if node.role is not NodeRole.LIST_ITEM
            else _item(node.id, LIST.y, node.name, x=60 * at, width=60)
            for at, node in enumerate(tree)
        ]
        return build(*nodes)

    monkeypatch.setattr(app, "_build", sideways)
    result = app.rows(app.listed())
    assert result.state is Completeness.PARTIAL and result.stopped is Stopped.NOT_FOLLOWED


# ---------------------------------------------------------------------------
# The caller's mistakes.
# ---------------------------------------------------------------------------


def test_what_is_not_a_list_or_not_there_is_an_error(monkeypatch) -> None:
    app = App(monkeypatch)
    tree = app.observe_tree().tree
    with pytest.raises(ValueError, match="is not a list"):
        app.rows(tree[BELOW_ID])
    listed = tree[LIST_ID]
    for wrong in ({"first": -1}, {"count": 0}, {"timeout": 0}):
        with pytest.raises(ValueError):
            app.rows(listed, **wrong)
    with pytest.raises(TypeError):
        app.find_row(listed, None)
    app.gone = True
    with pytest.raises(NodeInvalidated):
        app.rows(listed)
    assert app.log == []
