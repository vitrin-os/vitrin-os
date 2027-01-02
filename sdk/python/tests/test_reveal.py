# SPDX-License-Identifier: Apache-2.0
"""``Grant.reveal`` and ``Grant.click``: a node that is not on screen (P2.3.9).

Two halves. The bytes, against the mock core: ``reveal_node`` as the IDL
orders its arguments, and a click on a node in view, which sends no
``reveal_node``. And what the SDK decides, against an app simulated here: a
window with a list longer than it, which answers the ask, or only the wheel,
or neither, and which says itself which row a click landed on.

What a simulated app cannot say is whether a real toolkit behaves like one;
``tests/integration/test_real_reveal_node.py`` is the real chain.
"""

from __future__ import annotations

import math
from types import SimpleNamespace

import pytest

import flows
from mock_server import make_sealed_memfd
from vectors import frame, u32
from vitrin_os import (
    Bounds,
    Node,
    NodeRole,
    NodeState,
    Preempted,
    RateLimited,
    RevealFailed,
    StaleEpoch,
    Tree,
    TreeObservation,
    Verb,
    connect,
    reveal,
)
from vitrin_os import viewport
from vitrin_os.client import Grant
from vitrin_os.messages import encode_sync
from vitrin_os.protocol import Axis

# vitrin_actuator_pointer.reveal_node is request opcode 4, after click_node.
OP_CLICK_NODE = 3
OP_REVEAL_NODE = 4
EV_STALE = 2


def _node_act(opcode: int, node_id: int, expected_epoch: int) -> bytes:
    return frame(flows.POINTER_ID, opcode, u32(node_id) + u32(expected_epoch))


def _connect(server):
    return connect(
        server.path,
        identity=flows.IDENTITY,
        credential_type=flows.CREDENTIAL_TYPE,
        credential=flows.CREDENTIAL,
        timeout=5.0,
    )


# ---------------------------------------------------------------------------
# The bytes.
# ---------------------------------------------------------------------------


def test_reveal_goes_on_the_wire_as_reveal_node_and_its_stale_is_raised(server) -> None:
    stale = u32(int(Verb.ACTUATE_POINTER)) + u32(17) + u32(43) + u32(0)
    server.run(
        [
            *flows.granted_steps(),
            ("expect", _node_act(OP_REVEAL_NODE, 17, 41)),
            ("expect", encode_sync(1)),
            ("send", flows.done_frame(1)),
            ("expect", _node_act(OP_REVEAL_NODE, 17, 41)),
            ("expect", encode_sync(2)),
            ("send", frame(flows.GRANT_ID, EV_STALE, stale)),
            ("send", flows.done_frame(2)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    assert grant.actuate(reveal(17), expected_epoch=41) is None
    with pytest.raises(StaleEpoch) as excinfo:
        grant.actuate(reveal(17), expected_epoch=41)
    assert (excinfo.value.node_id, excinfo.value.current_epoch) == (17, 43)
    conn.close()


@pytest.mark.parametrize(("node_id", "epoch"), [(0, 1), (1, -1), (1, 1 << 32)])
def test_a_reveal_the_core_would_kill_the_connection_for_never_reaches_the_wire(
    server, node_id, epoch
) -> None:
    server.run([*flows.granted_steps(), ("expect", encode_sync(1)), ("send", flows.done_frame(1))])
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    with pytest.raises(ValueError):
        grant.actuate(reveal(node_id), expected_epoch=epoch)
    conn.sync()
    conn.close()


def _record(node_id: int, role: NodeRole, box: tuple[int, ...], kids: tuple = ()) -> bytes:
    """One canonical_v1 record with bounds, no states and no properties."""
    words = (node_id, int(role), 1, *box, 0, len(kids), *kids, 0)
    return u32(4 * len(words)) + b"".join(u32(word) for word in words)


def test_a_click_on_a_node_in_view_sends_no_reveal(server) -> None:
    payload = (
        b"VTRE"
        + u32(1)
        + u32(2)
        + u32(1)
        + _record(1, NodeRole.WINDOW, (0, 0, 4, 4), (17,))
        + _record(17, NodeRole.BUTTON, (1, 1, 2, 2))
    )
    server.run(
        [
            *flows.granted_steps(),
            ("expect", flows.observe_tree_frame()),
            (
                "send_fd",
                flows.tree_ready_frame(size=len(payload), version=41),
                make_sealed_memfd(payload),
            ),
            # The view's size, which is on no event but frame_ready: once.
            ("expect", flows.capture_frame_frame()),
            (
                "send_fd",
                flows.frame_ready_frame(width=4, height=4, stride=16),
                make_sealed_memfd(b"\x00" * 64),
            ),
            ("expect", _node_act(OP_CLICK_NODE, 17, 41)),
            ("expect", encode_sync(1)),
            ("send", flows.done_frame(1)),
            ("expect", _node_act(OP_CLICK_NODE, 17, 41)),
            ("expect", encode_sync(2)),
            ("send", flows.done_frame(2)),
        ]
    )
    conn = _connect(server)
    grant = conn.request_grant().await_consent()
    obs = grant.observe_tree()
    grant.click(obs.tree[17], expected_epoch=obs.epoch)
    grant.click(obs.ref(obs.tree[17]), expected_epoch=obs.epoch)
    conn.close()


# ---------------------------------------------------------------------------
# A simulated app.
# ---------------------------------------------------------------------------

#: The app's window, under eight rows the core keeps for itself: the view is
#: that much taller, and a tree's y is that much less than the view's.
VIEW = Bounds(0, 0, 400, 300)
BAND = 8
SIZE = (400, 308)
LIST = Bounds(0, 20, 400, 200)
ROW_H = 20
ROWS = 40
WINDOW_ID, LIST_ID, BELOW_ID, SPIN_ID, APP_ID = 1, 2, 3, 4, 5
ROW_IDS = 100  # row n is node 100 + n, its button 200 + n
BUTTON_IDS = 200


def _tree(specs: list[tuple], root: int) -> Tree:
    """``(id, role, bounds, name, children[, states[, value]])`` per node, in
    order."""
    nodes = {
        spec[0]: Node(
            id=spec[0],
            role=spec[1],
            states=frozenset(spec[5] if len(spec) > 5 else ()),
            bounds=spec[2],
            children=tuple(spec[4]),
            name=spec[3],
            value=spec[6] if len(spec) > 6 else None,
        )
        for spec in specs
    }
    parents = {child: node.id for node in nodes.values() for child in node.children}
    return Tree(
        nodes=nodes,
        order=tuple(nodes.values()),
        parents=parents,
        root=nodes[root],
        accept_synthetic=False,
    )


class App:
    """A grant over a realm whose app is a long list, with its own clock.

    It is the ``Grant`` the SDK sees: ``observe_tree`` reads the app's tree,
    ``actuate`` compares epochs as the core does and answers a stale act,
    ``click_node`` lands on whatever the app draws at that point. ``log`` is
    every request in order, ``pressed`` the app's receipt.
    """

    id = 7
    click = Grant.click
    reveal = Grant.reveal
    _tree_since = Grant._tree_since

    def __init__(self, monkeypatch, *, answers_ask=False, px_per_notch=77, **how) -> None:
        self.answers_ask = answers_ask
        self.px_per_notch = px_per_notch
        #: Seconds until the tree shows a scroll, and how long one glides.
        self.lag = how.get("lag", 0.0)
        self.glide = how.get("glide", 0.0)
        #: Another row's text in the same widgets once the list has moved.
        self.recycles = how.get("recycles", False)
        self.removes = how.get("removes", False)
        self.scoped = how.get("scoped", False)
        self.spin = how.get("spin", False)
        #: Over the window is the application, with a size of 0x0 (Chromium).
        self.sizeless = how.get("sizeless", False)
        #: The grant's token bucket: uses left, and its size and refill a second.
        self.budget = how.get("budget")
        self.rate = how.get("rate", 20.0)
        #: Something in the list that keeps the wheel for itself.
        self.swallows = how.get("swallows")
        self.button_x, self.button_width = how.get("button", (300, 80))
        self.refuses_scroll = how.get("refuses_scroll")
        self.now = 0.0
        self.offset = 0.0
        self.moves: list[tuple[float, float]] = []  # (when it is shown, offset)
        self.log: list[tuple] = []
        self.pressed: list[str] = []
        self.at = (0, 0)
        self.version = 1
        self._last: Tree | None = None
        self._epochs: dict[int, int] = {}
        self.pointer = SimpleNamespace(move=self._move, scroll=self._scroll)
        self._view = SimpleNamespace(
            _size=None,
            _tree_cache=SimpleNamespace(version=0, tree=None, accept_synthetic=False),
        )
        clock = SimpleNamespace(monotonic=lambda: self.now, sleep=self._sleep)
        monkeypatch.setattr(viewport, "time", clock)

    def _sleep(self, seconds: float) -> None:
        assert seconds > 0
        self.now += seconds
        if self.budget is not None:
            self.budget = min(self.rate, self.budget + self.rate * seconds)

    # -- the app ------------------------------------------------------------

    def _shown(self) -> tuple[float, bool]:
        """Where the list stands in the tree now, and whether it glides."""
        offset = 0.0
        for start, to in self.moves:
            done = self.now - start - self.lag
            if done < 0:
                break
            if done < self.glide:
                return offset + (to - offset) * done / self.glide, True
            offset = to
        return offset, False

    def _scroll_to(self, offset: float) -> None:
        self.offset = max(0.0, min(offset, float(ROWS * ROW_H - LIST.height)))
        self.moves.append((self.now, self.offset))

    def _row_name(self, n: int, offset: float) -> str:
        return f"Row {n + 1000 if self.recycles and offset else n}"

    def _build(self) -> Tree:
        offset, gliding = self._shown()
        state = (NodeState.IN_TRANSITION,) if gliding else ()
        rows = [n for n in range(ROWS) if not (self.removes and offset and n == 30)]
        specs: list[tuple] = []
        top = LIST.y - int(offset)
        for n in rows:
            y = top + n * ROW_H
            specs.append(
                (
                    ROW_IDS + n,
                    NodeRole.LIST_ITEM,
                    Bounds(0, y, 400, ROW_H),
                    self._row_name(n, offset),
                    [BUTTON_IDS + n],
                    state,
                )
            )
            specs.append(
                (
                    BUTTON_IDS + n,
                    NodeRole.BUTTON,
                    Bounds(self.button_x, y, self.button_width, ROW_H),
                    "Delete",
                    [],
                    state,
                )
            )
        listing = (LIST_ID, NodeRole.SCROLL_VIEW, LIST, None, [ROW_IDS + n for n in rows])
        if self.scoped:
            return _tree([listing, *specs], LIST_ID)
        extra = [(BELOW_ID, NodeRole.BUTTON, Bounds(0, 220, 400, 80), "Below", [])]
        if self.spin:
            extra.append((SPIN_ID, NodeRole.SPIN_BUTTON, Bounds(150, 100, 100, 40), "Amount", []))
        window = (
            WINDOW_ID,
            NodeRole.WINDOW,
            VIEW,
            "Mail (3)",
            [LIST_ID, *(spec[0] for spec in extra)],
        )
        if self.sizeless:
            over = (APP_ID, NodeRole.APPLICATION, Bounds(0, 0, 0, 0), "Browser", [WINDOW_ID])
            return _tree([over, window, listing, *specs, *extra], APP_ID)
        return _tree([window, listing, *specs, *extra], WINDOW_ID)

    def _latch(self) -> Tree:
        tree = self._build()
        old = self._last
        if old is None or dict(old.nodes) != dict(tree.nodes):
            self.version += 1
            for node in tree:
                if old is None or old.nodes.get(node.id) != node:
                    self._epochs[node.id] = self.version
            self._last = tree
        return self._last

    def _spend(self, verb: Verb) -> None:
        if self.budget is None:
            return
        if self.budget < 1:
            wait = math.ceil(1000 * (1 - self.budget) / self.rate)
            raise RateLimited(int(verb), wait, grant_id=self.id)
        self.budget -= 1

    # -- the grant ----------------------------------------------------------

    def observe(self):
        self._spend(Verb.OBSERVE)
        self._view._size = SIZE
        return SimpleNamespace(width=SIZE[0], height=SIZE[1])

    def observe_tree(self, *, accept_synthetic: bool = False) -> TreeObservation:
        self._spend(Verb.OBSERVE)
        tree = self._latch()
        self._view._tree_cache.version, self._view._tree_cache.tree = self.version, tree
        return TreeObservation(tree, self.version)

    def actuate(self, action, *, expected_epoch: int) -> None:
        self._spend(Verb.ACTUATE_POINTER)
        name = type(action).__name__.lower()
        self.log.append((name, action.node_id, expected_epoch))
        node = self._latch().nodes.get(action.node_id)
        moving = node is not None and NodeState.IN_TRANSITION in node.states
        if node is None or self._epochs[action.node_id] > expected_epoch or moving:
            raise StaleEpoch(
                verb=Verb.ACTUATE_POINTER,
                node_id=action.node_id,
                expected_epoch=expected_epoch,
                current_epoch=self.version,
                retry_after_epoch=self.version + 1 if moving else 0,
            )
        if name == "reveal":
            if self.answers_ask:
                y = (action.node_id % 100) * ROW_H
                self._scroll_to(min(max(self.offset, y + ROW_H - LIST.height), y))
            return
        x, y = node.bounds.center
        assert 0 <= x < VIEW.width and 0 <= y < VIEW.height, "the core clicks in the view only"
        if LIST.y <= y < LIST.y + LIST.height:
            n = int(y - LIST.y + self.offset) // ROW_H
            self.pressed.append(self._row_name(n, self.offset))
        else:
            self.pressed.append("Below")

    def _move(self, x: int, y: int) -> None:
        self._spend(Verb.ACTUATE_POINTER)
        self.at = (x, y)
        self.log.append(("move", x, y))

    def _scroll(self, axis: Axis, value120: int) -> None:
        if self.refuses_scroll is not None:
            raise self.refuses_scroll
        self._spend(Verb.ACTUATE_POINTER)
        self.log.append(("scroll", axis, value120))
        x, y = self.at[0], self.at[1] - BAND
        inside = LIST.y <= y < LIST.y + LIST.height
        if (box := self.swallows) and box.x <= x < box.x + box.width:
            inside = inside and not box.y <= y < box.y + box.height
        if inside and axis is Axis.VERTICAL and self.px_per_notch:
            self._scroll_to(self.offset + value120 * self.px_per_notch / 120)

    # -- what a test reads --------------------------------------------------

    def did(self, name: str) -> list[tuple]:
        return [entry for entry in self.log if entry[0] == name]


def _button(app: App, n: int) -> tuple[Node, int]:
    obs = app.observe_tree()
    return obs.tree[BUTTON_IDS + n], obs.epoch


# ---------------------------------------------------------------------------
# What the SDK does with it.
# ---------------------------------------------------------------------------


def test_one_click_reaches_a_far_row_through_the_app_without_the_wheel(monkeypatch) -> None:
    app = App(monkeypatch, answers_ask=True, lag=0.4, glide=0.5)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]
    assert [entry[0] for entry in app.log] == ["reveal", "click"]
    assert app.log[0] == ("reveal", node.id, epoch)
    assert app.log[1][2] > epoch, "the click is compared at the version it came into view at"


def test_an_application_without_a_size_leaves_the_wheel_its_place(monkeypatch) -> None:
    app = App(monkeypatch, sizeless=True)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"] and app.did("scroll")


@pytest.mark.parametrize("px_per_notch", [7, 53, 77, 190])
def test_an_app_that_does_not_answer_gets_the_wheel(monkeypatch, px_per_notch) -> None:
    app = App(monkeypatch, px_per_notch=px_per_notch, lag=0.1)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]
    assert len(app.did("reveal")) == len(app.did("click")) == 1
    assert 1 <= len(app.did("scroll")) <= 5, "steps are sized by what the last one moved"
    assert all(LIST.y <= y - BAND < LIST.y + LIST.height for _, _, y in app.did("move"))


def test_the_wheel_turns_back_for_a_row_above(monkeypatch) -> None:
    app = App(monkeypatch)
    app._scroll_to(500)
    node, epoch = _button(app, 2)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 2"]
    assert all(value < 0 for _, _, value in app.did("scroll"))


def test_a_smooth_scroll_is_waited_out(monkeypatch) -> None:
    app = App(monkeypatch, glide=0.6)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]


def test_a_node_in_view_is_clicked_and_nothing_else_is_sent(monkeypatch) -> None:
    app = App(monkeypatch)
    node, epoch = _button(app, 3)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 3"]
    assert app.log == [("click", node.id, epoch)]


def test_a_row_under_the_lists_edge_is_out_of_view(monkeypatch) -> None:
    # Row 12 is at y 260: inside the view, and where the app draws "Below".
    app = App(monkeypatch, answers_ask=True)
    node, epoch = _button(app, 12)
    assert VIEW.y <= node.bounds.y and node.bounds.y + ROW_H <= VIEW.height
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 12"]


def test_an_app_that_answers_neither_is_a_typed_error_and_nothing_is_clicked(monkeypatch) -> None:
    app = App(monkeypatch, px_per_notch=0)
    node, epoch = _button(app, 30)
    with pytest.raises(RevealFailed) as excinfo:
        app.click(node, expected_epoch=epoch, timeout=8.0)
    assert app.now <= 8.5
    assert app.pressed == [] and app.did("click") == []
    exc = excinfo.value
    assert (exc.node_id, exc.bounds) == (node.id, node.bounds)
    assert exc.retryable is False and "Nothing was clicked" in exc.guidance
    assert app.did("scroll"), "the wheel was tried"
    assert len({entry[1:] for entry in app.did("move")}) > 1, "at more than one place"


def test_the_timeout_ends_a_reveal_that_never_stands_still(monkeypatch) -> None:
    app = App(monkeypatch, answers_ask=True, glide=1000.0)
    node, epoch = _button(app, 30)
    with pytest.raises(RevealFailed):
        app.click(node, expected_epoch=epoch, timeout=3.0)
    assert app.now <= 3.5 and app.pressed == [] and app.did("scroll") == []


def test_a_row_drawn_into_the_same_widgets_is_not_clicked(monkeypatch) -> None:
    # The button keeps its id, its role and its name, "Delete". The row it is
    # in is another one, which only the row's own text says.
    for how in ({"answers_ask": True}, {}):
        app = App(monkeypatch, recycles=True, **how)
        node, epoch = _button(app, 30)
        with pytest.raises(StaleEpoch) as excinfo:
            app.click(node, expected_epoch=epoch)
        assert app.pressed == [] and app.did("click") == []
        assert excinfo.value.expected_epoch == epoch < excinfo.value.current_epoch


def test_a_node_that_goes_while_it_is_brought_in_is_stale(monkeypatch) -> None:
    app = App(monkeypatch, removes=True)
    node, epoch = _button(app, 30)
    with pytest.raises(StaleEpoch):
        app.click(node, expected_epoch=epoch)
    assert app.pressed == []


def test_a_node_that_changed_since_it_was_observed_is_not_asked_for_again(monkeypatch) -> None:
    app = App(monkeypatch, answers_ask=True)
    node, epoch = _button(app, 30)
    app._scroll_to(40)
    with pytest.raises(StaleEpoch):
        app.reveal(node, expected_epoch=epoch)
    assert [entry[0] for entry in app.log] == ["reveal"]


def _next_row_while_the_list_moves(app: App) -> tuple[Node, int]:
    """Row 30's button, observed while the list still glides from a scroll."""
    app._scroll_to(300)
    app._sleep(0.1)
    node, epoch = _button(app, 30)
    assert NodeState.IN_TRANSITION in node.states
    return node, epoch


@pytest.mark.parametrize("answers_ask", [True, False])
def test_a_row_still_moving_from_the_last_scroll_is_asked_for_once_it_settles(
    monkeypatch, answers_ask
) -> None:
    app = App(monkeypatch, answers_ask=answers_ask, glide=0.5)
    node, epoch = _next_row_while_the_list_moves(app)
    obs = app.reveal(node, expected_epoch=epoch)
    box = obs.tree[node.id].bounds
    assert LIST.y <= box.y and box.y + box.height <= LIST.y + LIST.height
    first, second = app.did("reveal")
    assert first == ("reveal", node.id, epoch)
    assert second[2] > epoch, "asked again at the version the row settled at"
    assert bool(app.did("scroll")) is not answers_ask


def test_a_row_that_never_settles_is_the_cores_refusal_at_the_timeout(monkeypatch) -> None:
    app = App(monkeypatch, answers_ask=True, glide=1000.0)
    node, epoch = _next_row_while_the_list_moves(app)
    start = app.now
    with pytest.raises(StaleEpoch) as excinfo:
        app.reveal(node, expected_epoch=epoch, timeout=3.0)
    assert excinfo.value.in_transition
    assert app.now - start <= 3.0
    assert [entry[0] for entry in app.log] == ["reveal"], "not asked while it moves"


def test_a_row_that_becomes_another_while_it_settles_is_not_asked_for_again(monkeypatch) -> None:
    # The old row's text stands until the list has come to rest at the top.
    app = App(monkeypatch, answers_ask=True, glide=0.5, recycles=True)
    app._scroll_to(300)
    app._sleep(1.0)
    app._scroll_to(0)
    app._sleep(0.1)
    node, epoch = _button(app, 30)
    assert NodeState.IN_TRANSITION in node.states
    with pytest.raises(StaleEpoch) as excinfo:
        app.reveal(node, expected_epoch=epoch)
    assert not excinfo.value.in_transition
    assert [entry[0] for entry in app.log] == ["reveal"]


def test_a_moving_row_of_an_older_tree_is_the_agents_to_decide(monkeypatch) -> None:
    # The SDK no longer has the tree the agent chose the row in, and the core
    # refuses a moving node whatever changed about it.
    app = App(monkeypatch, answers_ask=True, glide=0.5)
    node, epoch = _next_row_while_the_list_moves(app)
    app._sleep(0.1)
    assert app.observe_tree().epoch > epoch
    with pytest.raises(StaleEpoch) as excinfo:
        app.reveal(node, expected_epoch=epoch)
    assert excinfo.value.in_transition
    assert [entry[0] for entry in app.log] == ["reveal"]


def test_a_use_over_the_rate_is_repeated_and_another_refusal_is_not(monkeypatch) -> None:
    app = App(monkeypatch, budget=2.0)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]

    app = App(monkeypatch, refuses_scroll=Preempted(int(Verb.ACTUATE_POINTER)))
    node, epoch = _button(app, 30)
    with pytest.raises(Preempted):
        app.click(node, expected_epoch=epoch)
    assert app.pressed == []


@pytest.mark.parametrize("answers_ask", [True, False])
@pytest.mark.parametrize("rate", [2.0, 5.0, 10.0])
def test_a_grant_with_a_low_rate_gets_its_click_too(monkeypatch, rate, answers_ask) -> None:
    # The looks of the wait take the whole of such a budget, so the click
    # after them finds the bucket empty. It was not performed: it is repeated.
    app = App(monkeypatch, answers_ask=answers_ask, budget=rate, rate=rate)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch, timeout=30.0)
    assert app.pressed == ["Row 30"]


@pytest.mark.parametrize("px_per_notch", [40, 77])
def test_a_spot_that_moved_the_list_is_kept(monkeypatch, px_per_notch) -> None:
    # The middle of the list takes the wheel for itself, and nothing in the
    # tree says so. Going back there after each step that worked would waste
    # every other one.
    app = App(monkeypatch, swallows=Bounds(100, 100, 200, 40), px_per_notch=px_per_notch)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]
    spots = [entry[1:] for entry in app.did("move")]
    assert spots.count(spots[0]) == 1 and len(set(spots)) == 2


def test_a_node_wider_than_the_view_is_clicked_once_its_middle_shows(monkeypatch) -> None:
    app = App(monkeypatch, button=(10, 500))
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]
    assert {axis for _, axis, _ in app.did("scroll")} == {Axis.VERTICAL}


def test_reveal_returns_the_tree_the_node_is_in_view_in(monkeypatch) -> None:
    app = App(monkeypatch)
    node, epoch = _button(app, 30)
    obs = app.reveal(node, expected_epoch=epoch)
    box = obs.tree[node.id].bounds
    assert LIST.y <= box.y and box.y + box.height <= LIST.y + LIST.height
    assert obs.epoch > epoch and app.pressed == []


def test_the_wheel_is_not_turned_over_a_widget_it_could_change(monkeypatch) -> None:
    # The spin button is at the list's middle, the first place to stand.
    app = App(monkeypatch, spin=True)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]
    assert not any(150 <= x < 250 and 100 <= y - BAND < 140 for _, x, y in app.did("move"))


def test_under_a_node_grant_the_pointer_stays_in_the_granted_node(monkeypatch) -> None:
    app = App(monkeypatch, scoped=True)
    node, epoch = _button(app, 30)
    app.click(node, expected_epoch=epoch)
    assert app.pressed == ["Row 30"]
    assert all(LIST.y <= y - BAND < LIST.y + LIST.height for _, _, y in app.did("move"))


def test_a_timeout_that_is_not_positive_is_the_callers_mistake(monkeypatch) -> None:
    app = App(monkeypatch)
    node, epoch = _button(app, 30)
    with pytest.raises(ValueError):
        app.reveal(node, expected_epoch=epoch, timeout=0)
    assert app.log == []


# ---------------------------------------------------------------------------
# Where the next step goes, and what names a node.
# ---------------------------------------------------------------------------


def test_a_list_that_is_itself_out_of_view_is_brought_in_first() -> None:
    def tree(list_y: int) -> Tree:
        return _tree(
            [
                (1, NodeRole.ROOT_WEB_AREA, VIEW, None, [2]),
                (2, NodeRole.SCROLL_VIEW, Bounds(50, list_y, 100, 100), None, [3]),
                (3, NodeRole.BUTTON, Bounds(50, list_y + 400, 100, 20), "Far", []),
            ],
            1,
        )

    below = tree(900)
    point, axis, distance = viewport.plan_step(below, below[3], (400, 300))
    assert (point, axis, distance) == (VIEW.center, Axis.VERTICAL, 950 - 150)
    shown = tree(100)
    (x, y), axis, distance = viewport.plan_step(shown, shown[3], (400, 300))
    assert (x, y) == (100, 150), "now over the inner list"
    assert (axis, distance) == (Axis.VERTICAL, 510 - 150)


def test_a_window_smaller_than_the_view_is_in_the_middle_of_it() -> None:
    small = _tree(
        [
            (1, NodeRole.WINDOW, Bounds(0, 0, 200, 100), None, [2, 3]),
            (2, NodeRole.BUTTON, Bounds(10, 10, 20, 20), "In", []),
            (3, NodeRole.BUTTON, Bounds(10, 110, 20, 20), "Under the window", []),
        ],
        1,
    )
    assert viewport.in_view(small, small[2], (400, 300))
    assert not viewport.clickable(small, small[3], (400, 300)), "in the view, on no surface"
    point, _, distance = viewport.plan_step(small, small[3], (400, 300))
    assert (point, distance) == ((200, 150), 120 - 50)


def test_a_node_beside_the_view_is_scrolled_to_sideways() -> None:
    wide = _tree(
        [
            (1, NodeRole.WINDOW, VIEW, None, [2]),
            (2, NodeRole.BUTTON, Bounds(900, 100, 40, 20), "Right", []),
        ],
        1,
    )
    _, axis, distance = viewport.plan_step(wide, wide[2], (400, 300))
    assert (axis, distance) == (Axis.HORIZONTAL, 920 - 200)


@pytest.mark.parametrize(
    ("bounds", "states"),
    [(None, ()), (Bounds(10, 10, 0, 0), ()), (Bounds(10, 10, 20, 20), (NodeState.HIDDEN,))],
)
def test_a_node_with_nothing_to_see_is_never_in_view(bounds, states) -> None:
    tree = _tree(
        [
            (1, NodeRole.WINDOW, VIEW, None, [2]),
            (2, NodeRole.BUTTON, bounds, "Ghost", [], states),
        ],
        1,
    )
    assert not viewport.in_view(tree, tree[2], (400, 300))
    assert not viewport.clickable(tree, tree[2], (400, 300))


def _told(specs: list[tuple], node_id: int) -> tuple:
    tree = _tree(specs, specs[0][0])
    return viewport._told(tree, tree[node_id])


BOX = Bounds(0, 0, 10, 10)


def test_what_names_a_node_is_the_cores_own_rule() -> None:
    # The cases of crates/vitrin-core/src/semantic/naming.rs, over this
    # reader's own implementation of docs/protocol/07's "What names a node".
    def page(**change: str) -> list[tuple]:
        text = {
            "title": "Mail (3)",
            "heading": "Drafts",
            "pane": "Folder",
            "cell": "Ayse",
            "button": "Delete",
            "clock": "10:00",
            **change,
        }
        return [
            (1, NodeRole.WINDOW, BOX, text["title"], [2, 9]),
            (2, NodeRole.GROUP, BOX, text["pane"], [3, 4]),
            (3, NodeRole.HEADING, BOX, text["heading"], []),
            (4, NodeRole.ROW, BOX, None, [5, 6]),
            (5, NodeRole.CELL, BOX, text["cell"], []),
            (6, NodeRole.CELL, BOX, None, [7]),
            (7, NodeRole.BUTTON, BOX, text["button"], []),
            (9, NodeRole.LABEL, BOX, text["clock"], []),
        ]

    was = _told(page(), 7)
    assert _told(page(), 7) == was
    for renamed in ("heading", "pane", "cell", "button"):
        assert _told(page(**{renamed: "other"}), 7) != was, renamed
    for unrelated in ("title", "clock"):
        assert _told(page(**{unrelated: "other"}), 7) == was, unrelated


def test_rows_made_of_plain_containers_name_what_is_in_them() -> None:
    def cards(second: str) -> list[tuple]:
        return [
            (1, NodeRole.WINDOW, BOX, None, [2, 5]),
            (2, NodeRole.GENERIC_CONTAINER, BOX, None, [3, 4]),
            (3, NodeRole.LABEL, BOX, "Tea", []),
            (4, NodeRole.BUTTON, BOX, "Buy", []),
            (5, NodeRole.GENERIC_CONTAINER, BOX, None, [6, 7]),
            (6, NodeRole.LABEL, BOX, second, []),
            (7, NodeRole.BUTTON, BOX, "Buy", []),
        ]

    assert _told(cards("Coffee"), 7) != _told(cards("Cocoa"), 7)
    assert _told(cards("Coffee"), 4) == _told(cards("Cocoa"), 4)


def test_naming_a_node_deep_in_items_reads_each_node_once(monkeypatch) -> None:
    # An app chooses how deep its items are nested, and the text of each is
    # all the text inside it: read per item, this tree is two million nodes.
    depth = 2000

    def nested(leaf: str) -> list[tuple]:
        # Item n holds a label and item n + 1; the last holds the button.
        specs = [
            (n, NodeRole.LIST_ITEM, BOX, None, [depth + n, n + 1]) for n in range(1, depth)
        ]
        specs.append((depth, NodeRole.LIST_ITEM, BOX, None, [2 * depth]))
        specs += [(depth + n, NodeRole.LABEL, BOX, f"{leaf} {n}", []) for n in range(1, depth)]
        return [*specs, (2 * depth, NodeRole.BUTTON, BOX, "Delete", [])]

    digest, digests = viewport._digest, []

    def counted(*args) -> bytes:
        digests.append(None)
        return digest(*args)

    monkeypatch.setattr(viewport, "_digest", counted)
    was = _told(nested("Row"), 2 * depth)
    assert len(digests) <= 2 * depth
    assert _told(nested("Row"), 2 * depth) == was
    assert _told(nested("Line"), 2 * depth) != was


def test_an_unnamed_wrapper_renames_nothing() -> None:
    def item(*wrapper: tuple) -> list[tuple]:
        return [
            (1, NodeRole.LIST_ITEM, BOX, None, [2, 3, *(w[0] for w in wrapper)]),
            (2, NodeRole.LABEL, BOX, "Row 5", []),
            (3, NodeRole.BUTTON, BOX, "Delete", []),
            *wrapper,
        ]

    empty = (4, NodeRole.GENERIC_CONTAINER, BOX, None, [])
    assert _told(item(), 3) == _told(item(empty), 3)


FULL = "x" * 4096


def _spec(node_id: int, role: NodeRole, name=None, kids=(), value=None, bounds=BOX) -> tuple:
    return (node_id, role, bounds, name, list(kids), (), value)


def _run(node_id: int, value: str | None) -> tuple:
    """A piece of its parent's text (docs/protocol/12, "A text over 4096 bytes")."""
    return _spec(node_id, NodeRole.TEXT_RUN, value=value, bounds=None)


def test_an_edit_in_any_run_of_a_text_field_is_told_and_a_new_cut_is_not() -> None:
    def field(*texts: str | None) -> tuple:
        runs = [_run(n, text) for n, text in enumerate(texts, 2)]
        spec = _spec(1, NodeRole.MULTILINE_TEXT_INPUT, "Notes", [run[0] for run in runs])
        return _told([spec, *runs], 1)

    was = field(FULL, "Dear Ann")
    assert field(FULL, "Dear ", "Ann") == was, "the same text, cut elsewhere"
    assert field(FULL, "Dear Bob") != was
    assert field(FULL, "Dear Ann", None) != was, "a text that goes on"


def test_a_long_text_names_what_a_short_one_does() -> None:
    # What a user typed names nothing, in runs as in a `value`; a paragraph's
    # text names the row it is in.
    def save(role: NodeRole, tail: str) -> tuple:
        return _told(
            [
                _spec(1, NodeRole.LIST_ITEM, kids=[2, 5]),
                _spec(2, role, kids=[3, 4]),
                _run(3, FULL),
                _run(4, tail),
                _spec(5, NodeRole.BUTTON, "Save"),
            ],
            5,
        )

    assert save(NodeRole.TEXT_INPUT, "two") == save(NodeRole.TEXT_INPUT, "three")
    assert save(NodeRole.PARAGRAPH, "two") != save(NodeRole.PARAGRAPH, "three")


def test_a_long_text_makes_no_container_of_its_node() -> None:
    # Two long paragraphs side by side are no list of alike containers, and
    # rows whose texts differ in length are still one.
    def beside(tail: str) -> tuple:
        page = [
            _spec(1, NodeRole.SECTION, kids=[2, 5]),
            _spec(2, NodeRole.PARAGRAPH, kids=[3, 4]),
            _run(3, FULL),
            _run(4, tail),
            _spec(5, NodeRole.PARAGRAPH, kids=[6, 7]),
            _run(6, FULL),
            _run(7, "two"),
        ]
        return _told(page, 2)

    def row(tail: str) -> tuple:
        rows = [
            _spec(1, NodeRole.WINDOW, kids=[2, 7]),
            _spec(2, NodeRole.GROUP, kids=[3, 4, 5, 6]),
            _run(3, FULL),
            _run(4, "one"),
            _run(5, "more"),
            _spec(6, NodeRole.BUTTON, "Delete"),
            _spec(7, NodeRole.GROUP, kids=[8, 9, 10]),
            _run(8, FULL),
            _run(9, tail),
            _spec(10, NodeRole.BUTTON, "Delete"),
        ]
        return _told(rows, 10)

    def line(first: str) -> tuple:
        plain = [
            _spec(1, NodeRole.LIST, kids=[2, 4]),
            _spec(2, NodeRole.GROUP, kids=[3]),
            _run(3, first),
            _spec(4, NodeRole.GROUP, kids=[5]),
            _run(5, "Carol"),
        ]
        return _told(plain, 2)

    assert beside("one") == beside("three")
    assert row("two") != row("three")
    assert line("Alice") != line("Bob"), "a row that is one plain text_run is a row"


def test_disabled_and_moved_to_another_parent_are_told_apart() -> None:
    def button(parent: int, *states: NodeState) -> list[tuple]:
        return [
            (1, NodeRole.WINDOW, BOX, None, [2, 3]),
            (2, NodeRole.GROUP, BOX, None, [4] if parent == 2 else []),
            (3, NodeRole.GROUP, BOX, None, [4] if parent == 3 else []),
            (4, NodeRole.BUTTON, BOX, "Send", [], states),
        ]

    was = _told(button(2), 4)
    assert _told(button(2, NodeState.DISABLED), 4) != was
    assert _told(button(3), 4) != was
    assert _told(button(2, NodeState.FOCUSED), 4) == was, "focus names nothing"
