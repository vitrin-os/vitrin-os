# SPDX-License-Identifier: Apache-2.0
"""Bringing a node into view: what ``Grant.reveal`` and ``Grant.click`` run on.

A tree holds nodes that are not on screen, and ``click_node`` answers
``stale`` for one, because the core never clicks where a node is not. This
module gets the node there first, in two ways (P2.3.9):

1. **It asks the app**, with one ``reveal_node``. An admitted ``reveal_node``
   proves nothing: toolkits exist that answer "done" and scroll nothing, so
   nobody reports an outcome. What counts is the node's bounds in a later
   tree.
2. **It turns the wheel** when the bounds do not arrive in time: ordinary
   ``move`` and ``scroll`` requests, one step at a time, with the node's
   bounds read again after each. They are checked and recorded as what they
   are, like any other act of the agent.

**What "in view" means here.** Inside the realm view is not enough. A row
scrolled out under the edge of a list can still have bounds inside the view,
with another widget drawn there, and a click aimed at it would land on that
widget. So a node is in view when it is inside the view *and* inside every
scrolling container it is in, as far as the tree says which ancestors those
are (:data:`_CLIPS`). A page's own scrolling box that the tree calls a plain
container is not one the SDK can tell.

**Two coordinate spaces.** A tree's bounds are in the app surface's own
coordinates and the pointer's are the view's (:mod:`vitrin_os.tree`). The
core places a surface in the middle of the view and may keep rows along the
top edge for itself, and nothing on the wire says how many. So everything
here is worked out in the surface's coordinates (:func:`_view`), a point is
turned into the view's only to stand the pointer on it, and it can be off by
half those rows, which is why that point is in the middle of what it is
meant for where it can be. Clicks need none of this: ``click_node`` names the
node, and the core knows where it is.

**The node must stay the one the agent chose.** Scrolling moves the node, and
that is a new epoch, so the click after it is compared at the version the node
came into view at and no longer at the agent's own. What the compare-and-swap
would have caught in between, this module has to: a list that draws its next
rows into the same widgets turns "Delete" for one row into "Delete" for
another when it scrolls. So everything the core holds a node stale over,
except where it is, is compared with what the agent observed (:func:`_told`),
and a difference raises :class:`~vitrin_os.errors.StaleEpoch`.
"""

from __future__ import annotations

import hashlib
import time
from collections.abc import Callable, Iterator, Sequence
from functools import partial
from itertools import takewhile
from typing import TYPE_CHECKING, TypeVar

from .actions import click, reveal
from .errors import RateLimited, RevealFailed, StaleEpoch
from .protocol import MAX_NODE_STRING_BYTES, Axis, NodeRole, NodeState, Verb
from .tree import Bounds, Node, Tree

if TYPE_CHECKING:
    from .client import Grant, TreeObservation

_T = TypeVar("_T")

#: The app's share of the timeout: how long after ``reveal_node`` a node that
#: has not moved is still waited for before the wheel is turned.
_ASK_SHARE = 0.25
#: Between two observations. Each is one use of ``observe``, and a grant's
#: default budget is 20 uses a second for everything it does.
_POLL_S = 0.1
#: How long a node's bounds must stand still to be taken for final.
_STEADY_S = 0.3
#: How long a wheel step that moved nothing is waited for.
_STILL_S = 1.0
#: Wheel steps in a row that moved nothing, each with the pointer elsewhere,
#: after which the app is taken not to scroll.
_DEAD_STEPS = 3
_NOTCH = 120
_MOST_NOTCHES = 100
#: Toolkits round a scrolled position to whole pixels.
_SLACK = 1

#: Roles whose bounds clip what is inside them. ``ROOT_WEB_AREA`` is a page's
#: visible part, so a node scrolled up under the browser's toolbar is out.
_CLIPS = frozenset(
    {NodeRole.WINDOW, NodeRole.SCROLL_VIEW, NodeRole.ROOT_WEB_AREA, NodeRole.IFRAME}
)
#: A wheel turned over one of these can change its value.
_TAKES_VALUE = frozenset(
    {
        NodeRole.COMBO_BOX,
        NodeRole.EDITABLE_COMBO_BOX,
        NodeRole.NUMBER_INPUT,
        NodeRole.SLIDER,
        NodeRole.SPIN_BUTTON,
        NodeRole.TAB,
    }
)
#: ... and over one of these it can scroll that and not what is meant.
_TAKES_WHEEL = frozenset(
    {
        NodeRole.IFRAME,
        NodeRole.MULTILINE_TEXT_INPUT,
        NodeRole.SCROLL_BAR,
        NodeRole.SCROLL_VIEW,
    }
)

# What names a node, by the core's own rule (docs/protocol/
# 07-vitrin_actuator_pointer.md, "What names a node").
_SURFACES = frozenset(
    {
        NodeRole.APPLICATION,
        NodeRole.WINDOW,
        NodeRole.DOCUMENT,
        NodeRole.ROOT_WEB_AREA,
        NodeRole.IFRAME,
        NodeRole.IFRAME_PRESENTATIONAL,
    }
)
_ITEMS = frozenset(
    {
        NodeRole.ROW,
        NodeRole.LAYOUT_TABLE_ROW,
        NodeRole.LIST_ITEM,
        NodeRole.TREE_ITEM,
        NodeRole.LIST_BOX_OPTION,
        NodeRole.MENU_LIST_OPTION,
        NodeRole.MENU_ITEM,
        NodeRole.ARTICLE,
        NodeRole.COMMENT,
        NodeRole.ALERT,
        NodeRole.DIALOG,
        NodeRole.ALERT_DIALOG,
    }
)
_TEXT_TARGETS = frozenset(
    {
        NodeRole.TEXT_INPUT,
        NodeRole.MULTILINE_TEXT_INPUT,
        NodeRole.SEARCH_INPUT,
        NodeRole.DATE_INPUT,
        NodeRole.DATE_TIME_INPUT,
        NodeRole.WEEK_INPUT,
        NodeRole.MONTH_INPUT,
        NodeRole.TIME_INPUT,
        NodeRole.EMAIL_INPUT,
        NodeRole.NUMBER_INPUT,
        NodeRole.PASSWORD_INPUT,
        NodeRole.PHONE_NUMBER_INPUT,
        NodeRole.URL_INPUT,
        NodeRole.EDITABLE_COMBO_BOX,
    }
)
_RANGES = frozenset(
    {
        NodeRole.PROGRESS_INDICATOR,
        NodeRole.METER,
        NodeRole.SLIDER,
        NodeRole.SPIN_BUTTON,
        NodeRole.SCROLL_BAR,
        NodeRole.SPLITTER,
    }
)


# ---------------------------------------------------------------------------
# Rectangles, and where a node is.
# ---------------------------------------------------------------------------


def _cut(a: Bounds, b: Bounds) -> Bounds | None:
    """What ``a`` and ``b`` share, or ``None`` for nothing."""
    left, top = max(a.x, b.x), max(a.y, b.y)
    right = min(a.x + a.width, b.x + b.width)
    bottom = min(a.y + a.height, b.y + b.height)
    if right <= left or bottom <= top:
        return None
    return Bounds(left, top, right - left, bottom - top)


def _above(tree: Tree, node: Node) -> Iterator[Node]:
    """``node``'s ancestors, its parent first."""
    parent = tree.parent(node)
    while parent is not None:
        yield parent
        parent = tree.parent(parent)


def _clips(tree: Tree, node: Node) -> list[Bounds]:
    """The rectangles that clip ``node``, the outermost first."""
    clips = [
        above.bounds
        for above in _above(tree, node)
        if above.role in _CLIPS and above.bounds and above.bounds.width and above.bounds.height
    ]
    return clips[::-1]


def _off(at: int, size: int, region_at: int, region_size: int) -> int:
    """How far one axis is from in view: 0 when it is, else the signed
    distance between the two middles. What is larger than the region is in
    view when it fills it."""
    end, region_end = at + size, region_at + region_size
    if size <= region_size:
        placed = at >= region_at - _SLACK and end <= region_end + _SLACK
    else:
        placed = at <= region_at + _SLACK and end >= region_end - _SLACK
    if placed:
        return 0
    distance = (at + end - region_at - region_end) // 2
    return distance or 1


def _view(tree: Tree, node: Node, size: tuple[int, int]) -> Bounds:
    """The view, in the coordinates of the surface ``node`` is on.

    The window's own bounds say how large the surface is. Without a window,
    as under a ``node:`` grant, it is taken to fill the view.
    """
    width, height = size
    for above in (*_above(tree, node), node):
        if above.role is NodeRole.WINDOW and above.bounds:
            window = above.bounds
            return Bounds((window.width - width) // 2, (window.height - height) // 2, width, height)
    return Bounds(0, 0, width, height)


def _region(tree: Tree, node: Node, size: tuple[int, int]) -> Bounds | None:
    """The part of the view ``node`` can be seen in."""
    region: Bounds | None = _view(tree, node, size)
    for clip in _clips(tree, node):
        if region is None:
            return None
        region = _cut(region, clip)
    return region


def _reach(tree: Tree, region: Bounds) -> Bounds | None:
    """The part of ``region`` the pointer may stand in: under a ``node:``
    grant, only what is in the granted node, which is the tree's root.

    Chromium gives the application above its window a size of 0x0. An
    application is no widget and has no place, so that says nothing.
    """
    root = tree.root
    if root is None or root.bounds is None:
        return region
    if root.role is NodeRole.APPLICATION and not (root.bounds.width and root.bounds.height):
        return region
    return _cut(region, root.bounds)


def in_view(tree: Tree, node: Node, size: tuple[int, int]) -> bool:
    """Whether ``node`` is in view, by this module's meaning of it, in a view
    of ``size`` (width, height)."""
    region = _region(tree, node, size)
    box = node.bounds
    if region is None or box is None or not box.width or not box.height:
        return False
    return (
        NodeState.HIDDEN not in node.states
        and _off(box.x, box.width, region.x, region.width) == 0
        and _off(box.y, box.height, region.y, region.height) == 0
    )


def clickable(tree: Tree, node: Node, size: tuple[int, int]) -> bool:
    """Whether the point ``click_node`` aims at shows ``node``.

    The core clicks the middle of the node's rectangle cut to the surface
    and the view. It knows nothing of the containers in between, so this asks
    whether that point is inside them all.
    """
    region = _region(tree, node, size)
    surface: Bounds | None = _view(tree, node, size)
    for above in _above(tree, node):
        if surface is not None and above.role is NodeRole.WINDOW and above.bounds:
            surface = _cut(surface, above.bounds)
    seen = _cut(node.bounds, surface) if node.bounds and surface else None
    if region is None or seen is None or NodeState.HIDDEN in node.states:
        return False
    x, y = seen.center
    return region.x <= x < region.x + region.width and region.y <= y < region.y + region.height


# ---------------------------------------------------------------------------
# Whether it is still the node the agent observed.
# ---------------------------------------------------------------------------


def _is_run(node: Node) -> bool:
    """Whether ``node`` is a run of its parent's text, which carries a piece
    of a text no ``value`` holds, and not an element the app put there."""
    return (
        node.role == NodeRole.TEXT_RUN
        and node.name is None
        and node.bounds is None
        and not node.states
        and not node.children
    )


def _elements(tree: Tree, node: Node) -> list[Node]:
    """``node``'s children without the runs of its text. Runs that hold less
    than a ``value`` could are lines the app described itself, and stay."""
    children = tree.children(node)
    held = 0
    for child in takewhile(_is_run, children):
        held += len((child.value or "").encode())
        if held >= MAX_NODE_STRING_BYTES:
            return [other for other in children if not _is_run(other)]
    return list(children)


def _typed(tree: Tree, node: Node) -> tuple[object, ...]:
    """The text of a text target: its ``value``, its ``text_run`` children's
    joined, wherever they are cut, and whether it goes on past them."""
    runs = [child for child in tree.children(node) if child.role == NodeRole.TEXT_RUN]
    text = hashlib.blake2b(digest_size=16)
    for run in runs:
        text.update((run.value or "").encode())
    return node.value, text.digest(), any(_is_run(run) and run.value is None for run in runs)


def _digest(name: str, value: str, below: list[bytes]) -> bytes:
    """One short value for a node's own text and its children's."""
    digest = hashlib.blake2b(digest_size=16)
    for part in (name.encode(), value.encode(), *below):
        digest.update(len(part).to_bytes(4, "little"))
        digest.update(part)
    return digest.digest()


def _text(tree: Tree, node: Node, known: dict[int, bytes]) -> bytes:
    """A digest of every name and value in ``node``'s subtree, without what a
    user typed and without a range's reading; empty when there is none.

    ``known`` holds the digests one tree has so far, by node id, so each node
    is read once however many of the asked-for subtrees it is in: an app
    chooses how deep its items are nested.
    """
    # Every node before its children, so that reversed, each comes after them.
    order: list[Node] = []
    waiting = [node]
    while waiting:
        at = waiting.pop()
        if at.id not in known:
            order.append(at)
            waiting.extend(tree.children(at))
    for at in reversed(order):
        name = at.name or ""
        names_nothing = at.role in _TEXT_TARGETS or at.role in _RANGES
        value = "" if names_nothing else at.value or ""
        below = [
            known[child.id]
            for child in tree.children(at)
            if known[child.id] and not (names_nothing and _is_run(child))
        ]
        # A node with no text of its own is its children's, so a wrapper that
        # comes or goes around one changes nothing.
        if name or value or len(below) > 1:
            known[at.id] = _digest(name, value, below)
        else:
            known[at.id] = below[0] if below else b""
    return known[node.id]


def _repeats(tree: Tree, node: Node) -> bool:
    """Whether ``node`` is a container with a sibling built like it: a row of
    a list that is made of plain containers."""
    parent = tree.parent(node)
    shape = [child.role for child in _elements(tree, node)]
    if parent is None or not shape:
        return False
    return any(
        other.id != node.id
        and other.role == node.role
        and [child.role for child in _elements(tree, other)] == shape
        for other in tree.children(parent)
    )


def _told(tree: Tree, node: Node) -> tuple[object, ...]:
    """What the core holds ``node`` stale over, except where it is.

    Its role, whether it is disabled, a text target's text, its parent, and
    what names it: its own name, its ancestors' names and headings, and the
    text of the row, list item or dialog it is in.
    """
    known: dict[int, bytes] = {}
    names: list[tuple[object, ...]] = []
    for at in (node, *_above(tree, node)):
        surface = at.role in _SURFACES
        name = "" if surface else at.name or ""
        headings = tuple(
            _text(tree, child, known)
            for child in (() if at is node else tree.children(at))
            if child.role == NodeRole.HEADING
        )
        item = not surface and (at.role in _ITEMS or _repeats(tree, at))
        text = _text(tree, at, known) if item else b""
        if name or headings or text:
            names.append((name, headings, text))
    parent = tree.parent(node)
    return (
        node.role,
        NodeState.DISABLED in node.states,
        _typed(tree, node) if node.role in _TEXT_TARGETS else None,
        None if parent is None else parent.id,
        tuple(names),
    )


# ---------------------------------------------------------------------------
# One turn of the wheel.
# ---------------------------------------------------------------------------

# Where the pointer may stand in a region: its middle first, then outwards.
_SPOTS = sorted(
    ((x, y) for x in (0.5, 0.25, 0.75, 0.08, 0.92) for y in (0.5, 0.25, 0.75, 0.08, 0.92)),
    key=lambda spot: abs(spot[0] - 0.5) + abs(spot[1] - 0.5),
)


def _spots(
    tree: Tree, node: Node, region: Bounds, spots: Sequence[tuple[float, float]] = tuple(_SPOTS)
) -> list[tuple[int, int]]:
    """Points of ``region`` to turn the wheel at, the best first: none over a
    widget whose value the wheel can change, and last those over another
    scrolling widget."""
    path = {node.id, *(above.id for above in _above(tree, node))}
    others = [
        other
        for other in tree
        if other.id not in path and other.bounds and NodeState.HIDDEN not in other.states
    ]

    def over(point: tuple[int, int], roles: frozenset[NodeRole]) -> bool:
        x, y = point
        return any(
            other.role in roles
            and other.bounds is not None
            and other.bounds.x <= x < other.bounds.x + other.bounds.width
            and other.bounds.y <= y < other.bounds.y + other.bounds.height
            for other in others
        )

    points = [
        (region.x + int(region.width * x), region.y + int(region.height * y)) for x, y in spots
    ]
    safe = [point for point in dict.fromkeys(points) if not over(point, _TAKES_VALUE)]
    return sorted(safe, key=lambda point: over(point, _TAKES_WHEEL))


def plan_step(
    tree: Tree, node: Node, size: tuple[int, int], attempt: int = 0
) -> tuple[tuple[int, int], Axis, int] | None:
    """Where in the view to turn the wheel next, on which axis, and how many
    pixels the content has to move, or ``None`` when there is no such step.

    The scrolling containers are taken from the outside in: a list that is
    itself out of view is brought in first, with the pointer over what holds
    it, and then the node inside it. ``attempt`` picks the next-best point.
    """
    if node.bounds is None:
        return None
    view = _view(tree, node, size)
    goal, region = node.bounds, view
    for clip in _clips(tree, node):
        inner = _cut(region, clip)
        if (
            inner is None
            or inner.width < min(node.bounds.width, clip.width)
            or inner.height < min(node.bounds.height, clip.height)
        ):
            goal = clip
            break
        region = inner
    axis = Axis.VERTICAL
    distance = _off(goal.y, goal.height, region.y, region.height)
    if not distance:
        axis = Axis.HORIZONTAL
        distance = _off(goal.x, goal.width, region.x, region.width)
    if not distance:
        return None
    reach = _reach(tree, region)
    spots = _spots(tree, node, reach) if reach else []
    if not spots:
        return None
    x, y = spots[attempt % len(spots)]
    return (x - view.x, y - view.y), axis, distance


# ---------------------------------------------------------------------------
# The whole of it.
# ---------------------------------------------------------------------------


def patiently(use: Callable[[], _T], deadline: float) -> _T:
    """One use of a grant, waited for while the grant is out of budget: a
    rate-limited use was not performed, and its error says when to repeat it.
    One that cannot be repeated before ``deadline`` is raised."""
    while True:
        try:
            return use()
        except RateLimited as limited:
            wait = max(limited.retry_after_ms, 1) / 1000
            if time.monotonic() + wait >= deadline:
                raise
            time.sleep(wait)


class _Reveal:
    """One ``Grant.reveal`` or ``Grant.click``: the ask, the wait, and the
    wheel, until ``there`` says the node is where the caller needs it."""

    def __init__(
        self,
        grant: Grant,
        node_id: int,
        expected_epoch: int,
        timeout: float,
        there: Callable[[Tree, Node, tuple[int, int]], bool],
    ) -> None:
        if not timeout > 0:
            raise ValueError(f"timeout must be positive, not {timeout!r}")
        self._grant = grant
        self._node_id = node_id
        self._expected_epoch = expected_epoch
        self._there = there
        self._timeout = timeout
        self._deadline = time.monotonic() + timeout
        self._size = (0, 0)
        self._told: tuple[object, ...] = ()

    def run(self) -> TreeObservation:
        # The tree to compare later ones with. It is no older than the
        # agent's own observation, and the core's answer to the ask below
        # says that the node did not change between the two.
        before = self._grant._tree_since(self._expected_epoch)
        version = self._grant._view._tree_cache.version
        node = before.nodes.get(self._node_id)
        if node is not None:
            self._told = _told(before, node)
        try:
            self._ask(self._expected_epoch)
        except StaleEpoch as stale:
            # A node in transition is refused whatever its epoch, so that
            # answer does not say the node is as observed. Only the very tree
            # the agent observed can: with a newer one, the agent decides.
            if not stale.in_transition or node is None or version != self._expected_epoch:
                raise
            node = self._ask_once_settled(stale)
        if node is None:
            raise self._stale(version)
        self._size = self._measure()
        obs, done = self._watch(node.bounds, self._timeout * _ASK_SHARE)
        return obs if done else self._turn_the_wheel(obs)

    def _ask(self, epoch: int) -> None:
        self._patiently(
            partial(self._grant.actuate, reveal(self._node_id), expected_epoch=epoch)
        )

    def _ask_once_settled(self, stale: StaleEpoch) -> Node:
        """Ask again after the core refused the ask because the node was in
        transition, as the rows of a list are after the scroll the last reveal
        caused. Returns the node as it was when the ask was admitted.

        The refused ask never reached the app. It is repeated when a tree
        shows the node settled and still the one the agent chose, and not at
        the epoch the refusal names: that is an estimate, which a view that
        stops drawing may never reach. A node still in transition at the
        deadline raises the core's last refusal.
        """
        while True:
            if time.monotonic() + _POLL_S >= self._deadline:
                raise stale
            time.sleep(_POLL_S)
            obs = self._patiently(self._observe)
            node = obs.tree.nodes.get(self._node_id)
            if node is None or _told(obs.tree, node) != self._told:
                raise self._stale(obs.version)
            if NodeState.IN_TRANSITION in node.states:
                continue
            try:
                self._ask(obs.version)
            except StaleEpoch as again:
                if not again.in_transition:
                    raise
                stale = again
            else:
                return node

    def click(self) -> None:
        """Click the node, after :meth:`run` when its click point is not in
        view."""
        epoch = self._expected_epoch
        tree = self._patiently(partial(self._grant._tree_since, epoch))
        node = tree.nodes.get(self._node_id)
        # A node that is gone is the core's to answer: `stale`.
        if node is not None:
            size = self._grant._view._size or self._measure()
            if not clickable(tree, node, size):
                epoch = self.run().version
        self._patiently(partial(self._grant.actuate, click(self._node_id), expected_epoch=epoch))

    def _measure(self) -> tuple[int, int]:
        """The view's width and height, which are on no event but a frame's.
        They are the whole realm view's, whatever the grant covers."""
        frame = self._patiently(self._grant.observe)
        return frame.width, frame.height

    def _turn_the_wheel(self, obs: TreeObservation) -> TreeObservation:
        pointer = self._grant.pointer
        # Pixels per unit of value120, the fastest seen on each axis: how far
        # a notch goes is the app's own business, so it is measured.
        rates: dict[Axis, float] = {}
        # A spot that moved the content is kept: what lies over another one
        # and takes the wheel for itself still lies there at the next step.
        dead = spot = 0
        while dead < _DEAD_STEPS:
            node = obs.tree[self._node_id]
            step = plan_step(obs.tree, node, self._size, spot)
            if step is None:
                break
            (x, y), axis, distance = step
            units = _NOTCH
            # An app that counts whole notches does nothing for less than
            # one, so after a step that moved nothing the next is one.
            if axis in rates and not dead:
                units = max(1, min(round(abs(distance) / rates[axis]), _NOTCH * _MOST_NOTCHES))
            value120 = units if distance > 0 else -units
            self._patiently(partial(pointer.move, x, y))
            self._patiently(partial(pointer.scroll, axis, value120))
            was = node.bounds
            obs, done = self._watch(was, _STILL_S)
            if done:
                return obs
            now = obs.tree[self._node_id].bounds
            moved = 0
            if was and now:
                moved = abs(now.y - was.y) if axis is Axis.VERTICAL else abs(now.x - was.x)
            if moved:
                rates[axis] = max(rates.get(axis, 0.0), moved / units)
                dead = 0
            else:
                dead += 1
                spot += 1
        raise self._failed(obs)

    def _watch(self, origin: Bounds | None, wait: float) -> tuple[TreeObservation, bool]:
        """Observe until the node stands still in place (``True``), or stands
        still somewhere else (``False``): away from ``origin``, or still at it
        after ``wait`` seconds."""
        give_up = time.monotonic() + wait
        bounds: Bounds | None = None
        since: float | None = None
        while True:
            obs = self._patiently(self._observe)
            node = obs.tree.nodes.get(self._node_id)
            if node is None or _told(obs.tree, node) != self._told:
                raise self._stale(obs.version)
            now = time.monotonic()
            if since is None or node.bounds != bounds or NodeState.IN_TRANSITION in node.states:
                bounds, since = node.bounds, now
            if now - since >= _STEADY_S:
                if self._there(obs.tree, node, self._size):
                    return obs, True
                if node.bounds != origin or now >= give_up:
                    return obs, False
            if now >= self._deadline:
                raise self._failed(obs)
            time.sleep(_POLL_S)

    def _observe(self) -> TreeObservation:
        cache = self._grant._view._tree_cache
        return self._grant.observe_tree(accept_synthetic=cache.accept_synthetic)

    def _patiently(self, use: Callable[[], _T]) -> _T:
        """One use of the grant, waited for until the deadline. Every refusal
        but a rate-limited one is raised."""
        return patiently(use, self._deadline)

    def _stale(self, version: int) -> StaleEpoch:
        return StaleEpoch(
            verb=Verb.ACTUATE_POINTER,
            node_id=self._node_id,
            expected_epoch=self._expected_epoch,
            current_epoch=version,
            retry_after_epoch=0,
            grant_id=self._grant.id,
        )

    def _failed(self, obs: TreeObservation) -> RevealFailed:
        node = obs.tree.nodes.get(self._node_id)
        return RevealFailed(
            node_id=self._node_id,
            version=obs.version,
            bounds=None if node is None else node.bounds,
        )


def bring_into_view(
    grant: Grant, node_id: int, *, expected_epoch: int, timeout: float
) -> TreeObservation:
    """What :meth:`Grant.reveal <vitrin_os.client.Grant.reveal>` does."""
    return _Reveal(grant, node_id, expected_epoch, timeout, in_view).run()


def click_node(grant: Grant, node_id: int, *, expected_epoch: int, timeout: float) -> None:
    """What :meth:`Grant.click <vitrin_os.client.Grant.click>` does.

    It asks for less than :func:`bring_into_view`: a node wider than the view
    can be clicked long before all that fits of it is in view.
    """
    _Reveal(grant, node_id, expected_epoch, timeout, clickable).click()
