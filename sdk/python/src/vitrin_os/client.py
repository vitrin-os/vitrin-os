# SPDX-License-Identifier: Apache-2.0
"""The blocking object API: connect, handshake, grants, facets, frames.

Threadless and blocking by design (conventions section 4: the single
ordered event stream is what makes "send, then read until the terminal
event" correct with no extra machinery). Every reply-bearing request blocks
until its exactly-one terminal event; fire-and-forget actuations are
followed by the sync/done barrier idiom (section 6.4) so failure discovery
costs one round trip and surfaces as a typed exception.

The public shape mirrors PRD Document 2 section 18:

    conn = connect(path, identity=..., credential_type=..., credential=...)
    grant = conn.request_grant(realm="realm-0", resource=None,
                               verbs=("observe", "actuate.pointer", "actuate.text"))
    grant.await_consent()
    frame = grant.observe()
    obs = grant.observe_tree()
    node = obs.tree.find(role="button", name="Search")
    grant.click(node, expected_epoch=obs.epoch)
    grant.pointer.click(x, y)
    grant.text.type("hello\\n")
"""

from __future__ import annotations

import fcntl
import os
from collections import deque
from typing import Callable, Iterable, NoReturn

from . import listwalk, messages, png, protocol, viewport
from .actions import Click, NodeAct, Reveal, TypeInto
from .errors import (
    ConnectionClosed,
    MalformedTree,
    ObjectIdsExhausted,
    ServerContractViolation,
    StaleEpoch,
    fatal_error_by_code,
    refusal_error_by_code,
    resolution_error_by_outcome,
    rows_error_by_reason,
)
from .messages import (
    AttentionEvent,
    BoundEvent,
    ConsentStateEvent,
    DesignatedEvent,
    DoneEvent,
    ErrorEvent,
    Event,
    FrameReadyEvent,
    LaunchedEvent,
    PowerboxRefusedEvent,
    RefusedEvent,
    ResolvedEvent,
    RowsReadyEvent,
    RowsUnavailableEvent,
    StaleEvent,
    TreeReadyEvent,
)
from .protocol import (
    BTN_LEFT,
    Axis,
    ButtonState,
    ConsentState,
    DesignationKind,
    DesignationMode,
    Format,
    Outcome,
    Persistence,
    PowerboxRefusal,
    Refusal,
    RowsFailure,
    TreeFlags,
    Verb,
)
from .transport import Transport
from .tree import Node, NodeRef, Tree, TreeCache, decode_rows

__all__ = ["connect", "Connection", "Realm", "Grant", "Frame", "TreeObservation"]


def _parse_verbs(verbs: int | Verb | Iterable[str | Verb]) -> int:
    """Accept a Verb bitmask or an iterable of SDK dotted names / Verb bits."""
    if isinstance(verbs, int):
        bits = int(verbs)
    else:
        bits = 0
        for verb in verbs:
            if isinstance(verb, str):
                try:
                    bits |= protocol.VERB_BY_DOTTED_NAME[verb]
                except KeyError:
                    raise ValueError(
                        f"unknown verb {verb!r}; expected one of "
                        f"{sorted(protocol.VERB_BY_DOTTED_NAME)}"
                    ) from None
            else:
                bits |= int(verb)
    if bits == 0:
        raise ValueError("a petition's verb set MUST be non-zero")
    if bits & ~protocol.VERB_MASK:
        # An out-of-range verb bit is fatal invalid_argument server-side.
        raise ValueError(f"verb bits {bits:#x} outside the IDL's verb bitfield")
    # Bits inside the mask a given deployment may not serve are NOT refused
    # here: the core answers them "unsupported" on the grant, which is
    # recoverable and is the answer the caller is entitled to see. Pre-empting
    # it locally would hide a deployment difference behind a client-side error.
    #
    # vitrin-verb-set: unserved-verbs = observe_cursor
    #
    # One of them, observe.cursor, is refused by EVERY deployment today (no
    # cursor delivery), and any other by a deployment that declines it. The
    # first is derived from the reference core by `cargo xtask verb-sets
    # --check`, so it cannot fall behind; the second is a deployment property
    # and cannot be listed at all.
    return bits


class _Proxy:
    """Base of every wire object the client holds a handle to."""

    _interface: str

    def __init__(self, conn: "Connection", oid: int) -> None:
        self._conn = conn
        self.id = oid

    def _handle_event(self, event: Event) -> None:  # pragma: no cover - abstract
        raise NotImplementedError


class _HandshakeProxy(_Proxy):
    """Bootstrap object 1: the fatal-error channel and the sync barrier."""

    _interface = "vitrin_handshake"

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, DoneEvent):
            self._conn._done_cookies.add(event.cookie)
        # ErrorEvent is intercepted in Connection._dispatch_one and never
        # reaches here.


class _PrincipalProxy(_Proxy):
    _interface = "vitrin_principal"

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, BoundEvent):
            # bound carries the verifier-canonical identity, not an echo of
            # the claimed string.
            self._conn._bound_identity = event.identity
        elif isinstance(event, AttentionEvent):
            # The human pressed the compositor's attention key. It confers
            # nothing, so the SDK does nothing with it beyond counting it:
            # what a client should do is send the layout request it has
            # already staged and show the refusal if it lost the race. A
            # counter rather than a callback keeps this dependency-free and
            # keeps the SDK from implying the window is this client's.
            self._conn._attention_count += 1


class _ConsentProxy(_Proxy):
    _interface = "vitrin_consent"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, ConsentStateEvent):
            try:
                state = ConsentState(event.state)
            except ValueError:
                # A version-1 server never emits an undefined enum entry:
                # this is a server contract violation, never a ValueError
                # surfaced to the caller with the connection left open.
                self._conn._die_contract(
                    f"server sent undefined consent state {event.state}"
                )
            self._grant._consent_states.append(state)


class _ViewProxy(_Proxy):
    _interface = "vitrin_view"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant
        self._frames: deque[FrameReadyEvent] = deque()
        self._trees: deque[TreeReadyEvent] = deque()
        # What the unanswered `request_rows` carry, and the answers by it: the
        # one terminal here that is paired by a cookie and not by its order.
        self._rows_asked: set[int] = set()
        self._rows_answers: dict[int, RowsReadyEvent | RowsUnavailableEvent] = {}
        self._next_rows_cookie = 1
        # The tree this view object was last served, and its version: the
        # core keeps the versions it served per view object (P2.2.4), so the
        # cache that asks with one lives here too.
        self._tree_cache = TreeCache()
        # The size of the last frame captured, which is the view's.
        self._size: tuple[int, int] | None = None

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, FrameReadyEvent):
            self._frames.append(event)
        elif isinstance(event, TreeReadyEvent):
            self._trees.append(event)
        elif isinstance(event, RowsReadyEvent | RowsUnavailableEvent):
            if event.cookie not in self._rows_asked:
                if isinstance(event, RowsReadyEvent):
                    os.close(event.fd)
                self._conn._die_contract(
                    f"server answered a request_rows with cookie {event.cookie}, and none is open"
                )
            if isinstance(event, RowsUnavailableEvent):
                try:
                    RowsFailure(event.reason)
                except ValueError:
                    self._conn._die_contract(
                        f"server sent undefined rows_failure {event.reason}"
                    )
            self._rows_asked.discard(event.cookie)
            self._rows_answers[event.cookie] = event


class PointerActuator(_Proxy):
    """The pointer facet: move, button, scroll (fire-and-forget + barrier)."""

    _interface = "vitrin_actuator_pointer"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant

    def _handle_event(self, event: Event) -> None:  # no events in version 1
        pass

    def move(self, x: int, y: int, *, flush: bool = True) -> None:
        self._conn._send(messages.encode_move(self.id, x=x, y=y))
        if flush:
            self._conn._barrier(self._grant)

    def button(self, button: int, state: ButtonState, *, flush: bool = True) -> None:
        self._conn._send(
            messages.encode_button(self.id, button=button, state=int(state))
        )
        if flush:
            self._conn._barrier(self._grant)

    def scroll(self, axis: Axis, value120: int, *, flush: bool = True) -> None:
        self._conn._send(
            messages.encode_scroll(self.id, axis=int(axis), value120=value120)
        )
        if flush:
            self._conn._barrier(self._grant)

    def click(self, x: int, y: int, button: int = BTN_LEFT) -> None:
        """Move + press + release, bounded by one sync barrier."""
        self.move(x, y, flush=False)
        self.button(button, ButtonState.PRESSED, flush=False)
        self.button(button, ButtonState.RELEASED, flush=False)
        self._conn._barrier(self._grant)


class TextActuator(_Proxy):
    """The text facet: deliver a Unicode string (fire-and-forget + barrier)."""

    _interface = "vitrin_actuator_text"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant

    def _handle_event(self, event: Event) -> None:  # no events in version 1
        pass

    def type(self, text: str, *, flush: bool = True) -> None:
        self._conn._send(messages.encode_type(self.id, text=text))
        if flush:
            self._conn._barrier(self._grant)


class Frame:
    """One captured frame: a plain immutable value object, fd-free.

    Memfd lifecycle (the P1.8.2 decision): **close-after-copy**.
    ``observe()`` verifies the frame_ready memfd contract, copies the whole
    buffer out, and closes the fd before this object exists — a ``Frame``
    never owns a file descriptor, so there is nothing to close, no
    context-manager obligation, and the no-fd-leak acceptance ("fd count
    flat over a capture loop") holds unconditionally rather than only for
    callers who remember to release frames. The alternative (an
    mmap-backed lazy view) would defer nothing under the poll model (D6):
    every consumer — ``raw``, ``to_png``, a digest — reads the whole
    fresh-per-capture buffer exactly once either way, while the mapping
    would add a lifetime to manage.

    ``raw`` is the wire buffer verbatim (``stride * height`` bytes of
    little-endian xrgb8888) — the IDL's observation-digest domain — so a
    digest over ``raw`` equals a digest over the memfd. Pixel addressing
    is stride-generic per the IDL ("pixels are addressed only through this
    event's arguments"): row ``r`` begins at byte offset ``r * stride``
    and carries ``width * 4`` payload bytes. Version 1 additionally pins
    ``stride == width * 4`` on the wire (enforced at receipt in
    :meth:`Connection._verify_frame`); the generic form here is the
    later-version seam. XRGB→RGB conversion deliberately never touches
    ``raw``: it happens only at the presentation boundary, inside
    :meth:`to_png` (see :mod:`vitrin_os.png`).

    **The tree and the epoch (P2.3.6).** PRD Doc 2 §18 step 4 reads
    ``obs = grant.observe()`` and then ``obs.tree`` and ``obs.epoch``, so a
    frame from :meth:`Grant.observe` carries both: on the first read of
    either, the frame's grant observes the semantic tree
    (:meth:`Grant.observe_tree`, one more use of ``observe``), and both are
    that observation's. A caller that only wants pixels never pays for a
    tree. ``epoch`` is the version of ``tree``, so a node found in
    ``obs.tree`` is compared at the epoch it was found at, which is what
    :meth:`Grant.actuate` needs. It is **not** a claim that the pixels were
    composed at that epoch: ``frame_ready`` carries no epoch on the wire, and
    the frame was captured before the tree was observed.
    """

    __slots__ = ("_raw", "_grant", "_tree_obs", "format", "width", "height", "stride")

    def __init__(
        self, raw: bytes, *, format: Format, width: int, height: int, stride: int
    ) -> None:
        if width <= 0 or height <= 0:
            raise ValueError("frame dimensions must be positive")
        if stride < width * 4:
            raise ValueError(f"stride {stride} cannot hold {width} 4-byte pixels per row")
        if len(raw) != stride * height:
            raise ValueError(
                f"buffer holds {len(raw)} bytes, expected stride * height = {stride * height}"
            )
        self._raw = bytes(raw)
        self._grant: "Grant | None" = None
        self._tree_obs: TreeObservation | None = None
        self.format = format
        self.width = width
        self.height = height
        self.stride = stride

    @classmethod
    def _from_fd(
        cls, fd: int, *, format: Format, width: int, height: int, stride: int
    ) -> "Frame":
        """Materialize close-after-copy: read the whole buffer, close the fd.

        The fd is closed on every path — ownership transferred to us with
        ``frame_ready``, and nothing retains it past this call.
        """
        size = stride * height
        chunks: list[bytes] = []
        try:
            offset = 0
            while offset < size:
                chunk = os.pread(fd, size - offset, offset)
                if not chunk:
                    # Unreachable for a contract-verified memfd (exact fstat
                    # size, SHRINK seal); guards the direct-construction door.
                    raise OSError(f"frame buffer ended at byte {offset}, expected {size}")
                chunks.append(chunk)
                offset += len(chunk)
        finally:
            os.close(fd)
        return cls(b"".join(chunks), format=format, width=width, height=height, stride=stride)

    @property
    def raw(self) -> bytes:
        """The frame buffer exactly as the wire delivered it."""
        return self._raw

    def _observation(self) -> "TreeObservation":
        if self._tree_obs is None:
            if self._grant is None:
                raise ValueError("this frame was not captured by a grant, so it has no tree")
            self._tree_obs = self._grant.observe_tree()
        return self._tree_obs

    @property
    def tree(self) -> Tree:
        """The view's semantic tree, observed on first read (see the class)."""
        return self._observation().tree

    @property
    def epoch(self) -> int:
        """The version of :attr:`tree`: the epoch to act on its nodes at."""
        return self._observation().version

    @property
    def size(self) -> int:
        """Buffer size in bytes (``== stride * height == len(raw)``)."""
        return len(self._raw)

    def to_png(self, path: str | os.PathLike[str]) -> None:
        """Write the frame to ``path`` as a PNG.

        Pure stdlib and always available — the SDK never imports Pillow
        (see :mod:`vitrin_os.png` for the rationale and the determinism
        guarantees).
        """
        if self.format != Format.XRGB8888:
            raise ValueError(
                f"to_png supports xrgb8888 only, not {self.format!r} "
                "(the only format version-1 capture announces)"
            )
        data = png.encode_png(
            self._raw, width=self.width, height=self.height, stride=self.stride
        )
        with open(path, "wb") as out:
            out.write(data)

    def __repr__(self) -> str:
        return (
            f"<Frame {self.width}x{self.height} {self.format.name.lower()} "
            f"stride={self.stride}>"
        )


class TreeObservation:
    """One observed semantic tree: the PRD's ``obs``, with ``obs.tree``.

    Returned by :meth:`Grant.observe_tree`. Like :class:`Frame` it is a plain
    value object and owns no descriptor: the ``tree_ready`` memfd was
    verified, read and closed before this exists.

    ``tree`` is the decoded :class:`~vitrin_os.tree.Tree`; look nodes up with
    ``obs.tree.find(role, name)``. ``version`` is the view's epoch value at
    which the tree was current, in the one number space E2.3's epochs and
    E2.4's ``observed_epoch`` share; ``0`` means the view has stored no tree
    yet, and ``tree`` is then empty. The epoch moves on every change to what
    the view shows (new pixels, a latched tree, the view's geometry and its
    stacking), so a later observe can carry a higher version and the same
    tree.

    ``base_version`` is the version the reply's delta applied to, or
    ``None`` when the reply was a full tree (P2.2.5). It says how the tree
    arrived, never what it is: ``tree`` is whole either way.

    ``size`` is the byte count of the payload the reply carried, the
    ``tree_ready`` event's ``size``: a delta's bytes when it was a delta, the
    full tree's when it was not. It is what this observation cost on the
    wire, and what P2.2.7's delta-size measurement reads
    (``docs/benchmarks/semantic-deltas.md``). ``None`` for an observation
    built by hand rather than read off the wire.
    """

    __slots__ = ("_cache", "base_version", "size", "tree", "version")

    def __init__(
        self,
        tree: Tree,
        version: int,
        cache: TreeCache | None = None,
        *,
        base_version: int | None = None,
        size: int | None = None,
    ) -> None:
        self.tree = tree
        self.version = version
        self.base_version = base_version
        self.size = size
        self._cache = cache

    @property
    def epoch(self) -> int:
        """``version``, by the name PRD Doc 2 §18 gives it (``obs.epoch``):
        the ``expected_epoch`` to act on this tree's nodes at."""
        return self.version

    def ref(self, node: Node) -> NodeRef:
        """Hold ``node`` across later observations of the same view object.

        The reference resolves against the newest tree that view object was
        served: the same node with its new geometry when it moved, and
        :class:`~vitrin_os.errors.NodeInvalidated` once it is gone.
        """
        if self._cache is None:
            raise ValueError("this observation was not made by a view object, so it has no cache")
        if self.tree.nodes.get(node.id) is not node:
            raise ValueError(f"{node!r} is not a node of this observation's tree")
        return self._cache.ref(node)

    def __repr__(self) -> str:
        how = "full" if self.base_version is None else f"delta from {self.base_version}"
        return f"<TreeObservation version={self.version} {len(self.tree)} nodes, {how}>"


class _LauncherFacet(_Proxy):
    """`vitrin_launcher` — start the app the granted realm's template names.

    Reply-bearing, so this facet is the one that receives an event: exactly
    one :class:`~vitrin_os.messages.LaunchedEvent` per successful ``launch``,
    in request order. A refused launch arrives on the *grant* instead, as
    ``refused(realm.launch, …)``.
    """

    _interface = "vitrin_launcher"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant
        self._launched: deque[LaunchedEvent] = deque()

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, LaunchedEvent):
            self._launched.append(event)


class _PowerboxFacet(_Proxy):
    """`vitrin_powerbox` — ask the human to designate one file or one subtree.

    Reply-bearing, like :class:`_LauncherFacet`, and the shape of the reply is
    what makes it different from every other facet here: an ask has **three**
    possible terminals with **two** different answerers. ``designated`` and
    ``refused`` both arrive on this facet and carry what the human decided (or
    what the core made of the human's choice); ``refused(designate_file, …)``
    arrives on the *grant* and is the enforcement chokepoint deciding whether
    this grant may ask at all. Exactly one of the three arrives per ask, and
    the split is what lets a caller tell "the human said no" (worth asking
    again) from "your grant expired" (not).

    **Both of this facet's terminals share ONE queue, in arrival order.** Two
    queues would let a refusal overtake a designation with nothing noticing:
    the IDL's rule is exactly one terminal per request, in request order, and a
    client that sorted the two kinds apart on receipt could no longer check the
    order it was given. With one queue the head is the answer to the oldest
    unanswered ask, whichever kind it turned out to be.
    """

    _interface = "vitrin_powerbox"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant
        self._terminals: deque[DesignatedEvent | PowerboxRefusedEvent] = deque()
        # Asks sent on this facet whose terminal has not been claimed yet.
        #
        # It exists to BOUND the queue. "Exactly one terminal per request"
        # means terminals in flight can never outnumber asks outstanding, so a
        # terminal arriving when the queue is already as long as the number of
        # asks owed is one nothing asked for — a server contract violation.
        # That check earns its place here and would not elsewhere in this SDK:
        # an unclaimed `designated` holds a **file descriptor**, and with no
        # check it would sit in this queue unreachable and unclosed for the
        # life of the connection.
        #
        # A counter rather than a flag because the protocol permits pipelining
        # (terminals pair in request order); this SDK's blocking API sends one
        # ask at a time, so it never exceeds 1 today, and a flag would have to
        # be replaced rather than raised the day that changes.
        self._owed = 0

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, DesignatedEvent):
            self._accept(event, fd=event.fd)
        elif isinstance(event, PowerboxRefusedEvent):
            self._accept(event, fd=None)

    def _accept(
        self,
        event: DesignatedEvent | PowerboxRefusedEvent,
        *,
        fd: int | None,
    ) -> None:
        """Queue one terminal, or die contract.

        On every dying path the descriptor this event arrived with is closed
        first; on the queueing path it is not, because it is the caller's.
        """
        if len(self._terminals) >= self._owed:
            if fd is not None:
                # Ownership transferred to us with the event, and nobody will
                # ever claim it: close it before the connection dies, or it
                # leaks for the life of the process.
                os.close(fd)
            self._conn._die_contract(
                f"server sent a powerbox terminal on object {self.id} for an ask "
                f"that was never made ({len(self._terminals)} already queued, "
                f"{self._owed} owed)"
            )
        if isinstance(event, DesignatedEvent):
            try:
                # Undefined enum entries are a server contract violation,
                # validated here at dispatch — as the consent state and the
                # resolved outcome are — so a caller converting `kind`/`mode`
                # to their enums cannot be surprised by a value.
                DesignationKind(event.kind)
                DesignationMode(event.mode)
            except ValueError as exc:
                os.close(event.fd)
                self._conn._die_contract(
                    f"server sent designated with an undefined enum value: {exc}"
                )
        else:
            try:
                PowerboxRefusal(event.code)
            except ValueError:
                self._conn._die_contract(
                    f"server sent undefined powerbox refusal code {event.code}"
                )
        self._terminals.append(event)


class _LayoutFocusFacet(_Proxy):
    """`vitrin_layout_focus` — bind the output to the granted realm.

    Events: none. This interface deliberately offers no read of which realm
    holds the output; a holder learns the effect of its own request through a
    capture it holds separate `observe` authority for.
    """

    _interface = "vitrin_layout_focus"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant


class _LayoutArrangeFacet(_Proxy):
    """`vitrin_layout_arrange` — fill the output, or keep the app's own size."""

    _interface = "vitrin_layout_arrange"

    def __init__(self, conn: "Connection", oid: int, grant: "Grant") -> None:
        super().__init__(conn, oid)
        self._grant = grant


class Grant(_Proxy):
    """A capability handle, born pending; resolved exactly once, ever."""

    _interface = "vitrin_grant"

    def __init__(self, conn: "Connection", oid: int) -> None:
        super().__init__(conn, oid)
        self._resolved: ResolvedEvent | None = None
        self._refusals: deque[RefusedEvent] = deque()
        # `stale` answers (P2.3.2), in request order; never coalesced.
        self._stales: deque[StaleEvent] = deque()
        self._consent_states: list[ConsentState] = []
        # Facets are attached by Realm.request_grant right after minting.
        self.consent: _ConsentProxy
        self._view: _ViewProxy
        self.pointer: PointerActuator
        self.text: TextActuator
        # The two layout facets are minted on demand rather than co-minted:
        # `request_grant`'s five new_id arguments are frozen forever, so
        # every facet added after version 1 arrives as a structural mint on
        # the grant. Minting is always legal, so this is lazy purely to keep
        # a petition's id footprint at five for clients that never arrange.
        self._layout_focus: _LayoutFocusFacet | None = None
        self._layout_arrange: _LayoutArrangeFacet | None = None
        self._launcher: _LauncherFacet | None = None
        self._powerbox: _PowerboxFacet | None = None

    def _handle_event(self, event: Event) -> None:
        if isinstance(event, ResolvedEvent):
            if self._resolved is not None:
                # resolved is sent exactly once per grant, ever.
                self._conn._die_contract("server sent resolved twice on one grant")
            try:
                # Undefined enum entries from a version-1 server are a
                # contract violation (validated here, at dispatch, so the
                # effective_* properties can convert without surprises).
                Outcome(event.outcome)
                Persistence(event.persistence)
            except ValueError as exc:
                self._conn._die_contract(
                    f"server sent resolved with an undefined enum value: {exc}"
                )
            self._resolved = event
        elif isinstance(event, RefusedEvent):
            try:
                Refusal(event.code)
            except ValueError:
                self._conn._die_contract(
                    f"server sent undefined refusal code {event.code}"
                )
            self._refusals.append(event)
        elif isinstance(event, StaleEvent):
            self._stales.append(event)

    # -- petition lifecycle -------------------------------------------------

    def await_consent(self) -> "Grant":
        """Block until this petition's ``resolved`` event, then return self.

        Petition resolution is exempt from the sync barrier (it waits on an
        unbounded human consent delay), so this simply reads the event
        stream until this grant's terminal arrives. Raises the typed
        :class:`GrantResolutionError` subclass on any non-granted outcome.
        """
        self._conn._run_until(lambda: self._resolved is not None)
        assert self._resolved is not None
        if self._resolved.outcome != Outcome.GRANTED:
            raise resolution_error_by_outcome(self._resolved.outcome)
        return self

    @property
    def resolved(self) -> bool:
        return self._resolved is not None

    @property
    def effective_verbs(self) -> Verb:
        """The effective verb set the human chose (0 while pending/denied)."""
        return Verb(self._resolved.verbs if self._resolved else 0)

    @property
    def effective_persistence(self) -> Persistence:
        return Persistence(self._resolved.persistence if self._resolved else 0)

    @property
    def effective_expiry_ms(self) -> int:
        return self._resolved.expiry_ms if self._resolved else 0

    @property
    def consent_state(self) -> ConsentState | None:
        """The latest prompt-visibility state, if any was delivered."""
        return self._consent_states[-1] if self._consent_states else None

    # -- node-addressed acts (P2.3.6) ----------------------------------------

    def actuate(self, action: NodeAct, *, expected_epoch: int) -> None:
        """Act on one node, under compare-and-swap on ``expected_epoch``.

        PRD Doc 2 §18 step 5: ``grant.actuate(click(node.id),
        expected_epoch=obs.epoch)``. ``action`` is a
        :func:`~vitrin_os.actions.click` (``click_node`` on the pointer facet,
        needs ``actuate.pointer``), a :func:`~vitrin_os.actions.reveal`
        (``reveal_node``, the same facet and verb; :meth:`reveal` is the call
        that also waits for the node) or a :func:`~vitrin_os.actions.type_into`
        (``type_into`` on the text facet, needs ``actuate.text``).
        ``expected_epoch`` is the version of the tree the node was found in:
        the act is performed only if that node is still as it was then, and
        not mid-move.

        Sends the request and one sync barrier, so it returns once the core
        has judged the act. Returns ``None`` when the act was performed.
        Raises :class:`~vitrin_os.errors.StaleEpoch` when the core answered
        ``stale`` (nothing was delivered), and the typed
        :class:`~vitrin_os.errors.GrantRefused` when it refused the use.

        **It does not retry** (P2.3.6). Retrying inside the SDK would hide the
        false-reject rate P2.3.7 measures and turn it into a latency nobody
        sees, so the agent decides, as the PRD's pseudocode does: catch
        ``StaleEpoch``, observe again, find the element afresh.
        """
        if isinstance(action, Click):
            frame = messages.encode_click_node(
                self.pointer.id, node_id=action.node_id, expected_epoch=expected_epoch
            )
            verb = Verb.ACTUATE_POINTER
        elif isinstance(action, Reveal):
            frame = messages.encode_reveal_node(
                self.pointer.id, node_id=action.node_id, expected_epoch=expected_epoch
            )
            verb = Verb.ACTUATE_POINTER
        elif isinstance(action, TypeInto):
            frame = messages.encode_type_into(
                self.text.id,
                node_id=action.node_id,
                text=action.text,
                expected_epoch=expected_epoch,
            )
            verb = Verb.ACTUATE_TEXT
        else:
            raise TypeError(
                f"actuate takes click(...), reveal(...) or type_into(...), not {action!r}"
            )
        self._conn._send(frame)
        self._conn._barrier(self)
        # Every node-addressed act answered `stale` is answered, in request
        # order, before the barrier's `done`; this call sent exactly one.
        stale = None
        while self._stales:
            event = self._stales.popleft()
            if event.node_id == action.node_id and event.verb == verb:
                stale = event
        if stale is not None:
            raise StaleEpoch(
                verb=stale.verb,
                node_id=stale.node_id,
                expected_epoch=expected_epoch,
                current_epoch=stale.current_epoch,
                retry_after_epoch=stale.retry_after_epoch,
                grant_id=self.id,
            )

    def reveal(
        self, node: Node | NodeRef, *, expected_epoch: int, timeout: float = 10.0
    ) -> TreeObservation:
        """Bring ``node`` into view, and return the tree it is in view in.

        Asks the app with one ``reveal_node`` at ``expected_epoch``, the
        version of the tree the node was found in, and then observes until
        the node's bounds stand still in view. An app that does not answer
        that (GTK 4 and Qt 6 do not) gets the wheel instead: ordinary ``move``
        and ``scroll`` requests, sized by the bounds the tree gives and
        checked after each step. Everything sent is an ordinary use of this
        grant, so it needs ``observe`` and ``actuate.pointer``, and a use that
        is over the rate is repeated after the wait its refusal names. An ask
        the core refused because the node was still in transition, as rows are
        just after a scroll, is repeated once the node has settled, if
        ``expected_epoch`` is that of the newest tree this view was served.

        In view means inside the view and inside every scrolling container
        the tree names (:mod:`vitrin_os.viewport`). ``obs.epoch`` of the
        returned observation is the epoch to act on the node at: the one the
        agent had is stale once the node moved.

        Raises :class:`~vitrin_os.errors.RevealFailed` when neither way
        brought the node into view within ``timeout`` seconds;
        :class:`~vitrin_os.errors.StaleEpoch` when the node is not as the
        agent observed it, also when scrolling made it so (a list may draw
        another row into the same widgets), or is still in transition at the
        timeout; and the typed
        :class:`~vitrin_os.errors.GrantRefused` when the core refused a use.
        The view stays where it was scrolled to in every case.
        """
        return viewport.bring_into_view(
            self, node.id, expected_epoch=expected_epoch, timeout=timeout
        )

    def click(
        self, node: Node | NodeRef, *, expected_epoch: int, timeout: float = 10.0
    ) -> None:
        """Click ``node``, bringing it into view first when it is out of it.

        For a node in view this is ``actuate(click(node.id),
        expected_epoch=...)`` and nothing else. For one whose click point is
        not in view, it is what :meth:`reveal` does, until that point is in
        view, and then the click at the version the node got there at. Like
        :meth:`actuate` it clicks at most once and never repeats a click the
        core answered ``stale``. A use over the rate was not performed, so
        that one is repeated, within ``timeout``.

        Raises what :meth:`actuate` and :meth:`reveal` raise. Nothing was
        clicked when it raises. The first call on a grant that has captured
        no frame captures one, because the view's size is on no other event.
        """
        viewport.click_node(self, node.id, expected_epoch=expected_epoch, timeout=timeout)

    # -- the rows of a list (P2.2.11) ------------------------------------------

    def rows(
        self, node: Node | NodeRef, first: int = 0, count: int = 200, *, timeout: float = 120.0
    ) -> listwalk.ListRows:
        """The rows of the list ``node``, from ``first`` on and at most
        ``count``, also those that are not in the tree.

        A virtualized list has nodes only for the rows near the view. When the
        rows asked for are in the tree they are taken from it and nothing is
        sent. For the others the app itself is asked, which needs no more than
        ``observe`` and moves nothing on screen (P2.5.7). A row it hands over
        is not ``drawn``: its nodes have no bounds and are not in the view's
        tree, so nothing can act on them before the row is on screen
        (:meth:`find_row` with ``put_back=False`` brings it there). One call
        takes as much from an app as a tree may hold and is then ``full``.

        Most apps cannot be asked. For those the wheel is turned over the list,
        one step at a time, and what each step shows is joined to what was
        read. **That moves what the person sees, and an endless feed may load
        more.** It needs ``actuate_pointer``: without it the result is what the
        tree holds, and ``partial``.

        The result says what is known (:class:`~vitrin_os.listwalk.ListRows`):
        ``state`` is ``complete`` only when the app's own total was met,
        ``missing`` names every row asked for and not read, ``stopped`` says
        why a read ended early, and ``next`` is the ``first`` of the next page.
        Each row carries the epoch it was read at.

        Afterwards the list is put back where it was. When a person uses the
        realm's input the read ends, with the rows it has, and the list is left
        to them. A short touch can go unseen when the grant has less than some
        three uses a second, or the tree takes over half a second to read.
        ``timeout`` bounds the reading; putting the list back may take as long
        again, or 15 seconds if that is more.

        Raises :class:`~vitrin_os.errors.NodeInvalidated` when ``node`` is not
        in the tree any more, :class:`ValueError` when it is not a list, and
        the typed :class:`~vitrin_os.errors.GrantRefused` when the core refused
        a use for another reason than the rate or the person's input. The list
        is then left where it is. When the app can be asked and its rows did
        not come, raises a :class:`~vitrin_os.errors.RowsUnavailable`:
        :class:`~vitrin_os.errors.RowsTimedOut` for an app that did not answer.
        """
        return listwalk.read_rows(self, node.id, first, count, timeout)

    def find_row(
        self,
        node: Node | NodeRef,
        match: str | Callable[[listwalk.Row], bool],
        first: int = 0,
        *,
        timeout: float = 120.0,
        put_back: bool = True,
    ) -> listwalk.FoundRow:
        """The first row of the list ``node`` that matches, reading no further
        than it.

        ``match`` is the whole text of the row, or of a node in it, as a
        string, or a callable that is given each
        :class:`~vitrin_os.listwalk.Row`. In a list that gives no positions a
        callable can be given a row twice: with ``index`` ``None``, and with
        its index once that is known. While it runs, nothing watches for a
        person's input. The rows in the tree are looked at first and then the
        list is read from ``first`` on by turning the wheel, also when the app
        could be asked for its rows: a row is looked for to act on it, and for
        that it has to be on screen. Of two rows alike, the one met first is
        returned.

        ``put_back=False`` leaves the list with the match where it can be acted
        on: ``grant.click(found.row.node, expected_epoch=found.row.epoch)``.
        When the tree does not say which part of the list is seen, as on the
        web, that takes a turn of the wheel also for a row that was in the tree
        from the start, and one ``reveal_node`` or more. ``found.read.stopped``
        is ``None`` if it worked. With the list put back, a row that was not in
        the tree before is not in it any more.

        Raises what :meth:`rows` raises, but for
        :class:`~vitrin_os.errors.RowsUnavailable`, and whatever ``match``
        raises.
        """
        return listwalk.find_row(self, node.id, match, first, timeout, put_back)

    def _ask_rows(self, node_id: int, first: int, count: int) -> tuple[Tree, int, int] | None:
        """One ``request_rows``: the rows the app hands over, the version they
        were taken at and the bytes they came in, or ``None`` when it does not
        hand over this list's.

        A use of ``observe`` like :meth:`observe_tree`, refused the same way.
        It blocks until the terminal, which the core owes within seconds
        whatever the app does, so this sets no time of its own.
        """
        view = self._view
        # What an interrupted call left behind; its descriptor is this end's.
        for left in view._rows_answers.values():
            if isinstance(left, RowsReadyEvent):
                os.close(left.fd)
        view._rows_answers.clear()
        cookie = view._next_rows_cookie
        view._next_rows_cookie = cookie + 1 & 0xFFFFFFFF
        request = messages.encode_request_rows(
            view.id, cookie=cookie, node_id=node_id, first=first, count=count
        )
        view._rows_asked.add(cookie)
        self._conn._send(request)
        self._conn._run_until(
            lambda: cookie in view._rows_answers or self._first_refusal(Verb.OBSERVE) is not None
        )
        answer = view._rows_answers.pop(cookie, None)
        if answer is None:
            view._rows_asked.discard(cookie)
            refusal = self._first_refusal(Verb.OBSERVE)
            assert refusal is not None
            self._refusals.remove(refusal)
            raise refusal_error_by_code(
                refusal.verb, refusal.code, refusal.retry_after_ms, grant_id=self.id
            )
        if isinstance(answer, RowsReadyEvent):
            payload = self._conn._take_payload(answer.fd, answer.size, "rows_ready")
            rows = decode_rows(payload, first=first, count=count, version=answer.version)
            return rows, answer.version, answer.size
        error = rows_error_by_reason(
            answer.reason,
            node_id=node_id,
            first=first,
            count=count,
            version=view._tree_cache.version,
        )
        if error is not None:
            raise error
        return None

    def _tree_since(self, version: int) -> Tree:
        """The newest tree this view was served, if it is no older than
        ``version``; else a new one."""
        cache = self._view._tree_cache
        if cache.version and cache.version >= version:
            return cache.tree
        return self.observe_tree(accept_synthetic=cache.accept_synthetic).tree

    # -- layout --------------------------------------------------------------

    def focus(self) -> None:
        """Show the granted realm and send the human's input there.

        Fire-and-forget: no terminal event, so this returns as soon as the
        request is on the wire. A refusal arrives on the grant and surfaces
        at the next :meth:`Connection.sync` or the next reply-bearing call —
        the sync-barrier discovery idiom, which is how every fire-and-forget
        refusal is discovered.

        Showing a realm and directing the human's own keyboard and pointer to
        it are **one act**: there is no verb set that separates them, because
        routing a human's keys to a realm they cannot see is focus theft in
        its sharpest form.
        """
        self._conn._send(messages.encode_focus(self._focus_facet().id))

    def set_fullscreen(self, fullscreen: bool) -> None:
        """Make the granted realm fill the output, or stop making it.

        Fire-and-forget, like :meth:`focus`.

        The two modes differ only in whether the realm's view size *tracks*
        the output's, so while the realm is already at the output's **usable**
        size they are indistinguishable and this changes nothing observable.
        That is the protocol's own statement, not this SDK's simplification.

        The usable size, not the output's: a core may reserve rows along the
        top edge for chrome of its own — a trusted indicator band, a status
        strip — and `configure` carries what is left, so an app never lays out
        for rows it will not see. How many rows, or whether any, is a
        deployment property; nothing in this SDK computes it and no client
        needs to.
        """
        facet = self._arrange_facet()
        mode = (
            protocol.LayoutMode.FULLSCREEN if fullscreen else protocol.LayoutMode.WINDOWED
        )
        self._conn._send(messages.encode_set_fullscreen(facet.id, mode=mode))

    # -- launch --------------------------------------------------------------

    def launch(self) -> str:
        """Start the granted realm's template, returning the new realm's id.

        Reply-bearing (one request, one terminal), exactly like
        :meth:`observe`: sends ``launch`` and blocks until ``launched``
        (returned as the new realm's id) or ``refused(realm.launch, …)``
        (raised as the typed exception — :class:`~vitrin_os.errors.AtCapacity`
        when the deployment is at its realm limit).

        **It takes no arguments, and cannot.** The realm this grant was
        petitioned over names a template; the template names the program.
        Choosing *which* program to run is done by petitioning over a
        different realm, in front of the human, never by an argument here.

        The returned id is minted by the server and is **opaque** — pass it
        straight to :meth:`Connection.get_realm`, do not parse or predict it.
        Launching confers nothing over what was launched: observing or
        actuating the new realm is a separate petition.
        """
        facet = self._launcher_facet()
        self._conn._send(messages.encode_launch(facet.id))
        self._conn._run_until(
            lambda: facet._launched or self._first_refusal(Verb.REALM_LAUNCH) is not None
        )
        refusal = self._first_refusal(Verb.REALM_LAUNCH)
        if not facet._launched and refusal is not None:
            self._refusals.remove(refusal)
            raise refusal_error_by_code(
                refusal.verb, refusal.code, refusal.retry_after_ms, grant_id=self.id
            )
        return facet._launched.popleft().realm

    def _launcher_facet(self) -> _LauncherFacet:
        if self._launcher is None:
            oid = self._conn._allocate_ids(1)[0]
            self._launcher = _LauncherFacet(self._conn, oid, self)
            self._conn._register(self._launcher)
            self._conn._send(messages.encode_get_launcher(self.id, facet_id=oid))
        return self._launcher

    def _powerbox_facet(self) -> _PowerboxFacet:
        """Mint (once) the powerbox facet this grant asks for designations on.

        Minting is structural, always legal and silent — a grant that does not
        hold `designate_file` mints fine and is refused on first *use*, because
        refusing the mint would make it an oracle for what the grant holds. So
        there is nothing to wait for here and no failure to report.
        """
        if self._powerbox is None:
            oid = self._conn._allocate_ids(1)[0]
            self._powerbox = _PowerboxFacet(self._conn, oid, self)
            self._conn._register(self._powerbox)
            self._conn._send(messages.encode_get_powerbox(self.id, facet_id=oid))
        return self._powerbox

    def _focus_facet(self) -> _LayoutFocusFacet:
        if self._layout_focus is None:
            oid = self._conn._allocate_ids(1)[0]
            self._layout_focus = _LayoutFocusFacet(self._conn, oid, self)
            self._conn._register(self._layout_focus)
            self._conn._send(messages.encode_get_layout_focus(self.id, facet_id=oid))
        return self._layout_focus

    def _arrange_facet(self) -> _LayoutArrangeFacet:
        if self._layout_arrange is None:
            oid = self._conn._allocate_ids(1)[0]
            self._layout_arrange = _LayoutArrangeFacet(self._conn, oid, self)
            self._conn._register(self._layout_arrange)
            self._conn._send(messages.encode_get_layout_arrange(self.id, facet_id=oid))
        return self._layout_arrange

    # -- observation --------------------------------------------------------

    def observe(self) -> Frame:
        """Capture one frame (reply-bearing: one request, one terminal).

        Sends ``capture_frame`` and blocks until its terminal event:
        ``frame_ready`` (returned as a verified :class:`Frame`) or
        ``refused(observe, ...)`` (raised as the typed exception). The
        returned frame is a value object — the memfd was verified, copied,
        and closed before this returns, so callers hold no descriptor and
        owe no cleanup (poll model, D6: one fresh frame per call).
        """
        view = self._view
        self._conn._send(messages.encode_capture_frame(view.id))
        self._conn._run_until(
            lambda: view._frames or self._first_refusal(Verb.OBSERVE) is not None
        )
        refusal = self._first_refusal(Verb.OBSERVE)
        if not view._frames and refusal is not None:
            self._refusals.remove(refusal)
            # `self` is the grant the refused event was dispatched on, so
            # self.id is its id — the same payload the actuation path carries
            # (P1.8.3 criterion 3).
            raise refusal_error_by_code(
                refusal.verb, refusal.code, refusal.retry_after_ms, grant_id=self.id
            )
        frame = self._conn._verify_frame(view._frames.popleft())
        frame._grant = self
        view._size = (frame.width, frame.height)
        return frame

    def observe_tree(self, *, accept_synthetic: bool = False) -> TreeObservation:
        """Observe the view's semantic tree (reply-bearing, like :meth:`observe`).

        Sends ``observe_tree`` and blocks until its terminal event:
        ``tree_ready`` (returned as a :class:`TreeObservation`, whose
        ``tree`` has ``find``/``find_all``) or ``refused(observe, ...)``
        (raised as the typed exception). It is a use of the ``observe`` verb
        through the same chokepoint and rate bucket as a capture, so a grant
        that can capture can observe a tree and no new verb is involved.

        ``accept_synthetic`` (E2.4) asks for nodes inferred from pixels as
        well as app-reported ones. **It defaults off**, and it is here now so
        that E2.4 fills a slot rather than changing a default: without it, a
        reply carrying a synthetic node or the ``synthetic`` tree flag is
        refused by this SDK, because the observer did not agree to see one.

        **Incremental (P2.2.5).** The view object keeps the tree it was last
        served and asks with its version as ``since_version``; the core
        answers with a delta against it or, when a resync trigger holds,
        with a full tree. Either way ``obs.tree`` is the whole current tree,
        the one a full tree at ``obs.version`` decodes to: a delta's result
        is checked against every rule of a full tree before it is kept.
        ``obs.base_version`` says which it was (the version the delta
        applied to, ``None`` for a full tree). A delta that breaks a rule is
        refused whole, the held tree is dropped, and the SDK asks once more
        with ``since_version`` 0, as the format page says a reader does; that
        costs one round trip and loses nothing.

        Hold a node across observations with :meth:`TreeObservation.ref`:
        the reference resolves to the same node in every later tree, with
        its new geometry, and raises
        :class:`~vitrin_os.errors.NodeInvalidated` once the node is gone.

        A payload that is not well-formed raises
        :class:`~vitrin_os.errors.MalformedTree` and **leaves the connection
        open** (see that class).
        """
        view = self._view
        cache = view._tree_cache
        since_version = cache.since_version(accept_synthetic=accept_synthetic)
        try:
            return self._observe_tree_once(since_version, accept_synthetic=accept_synthetic)
        except MalformedTree:
            if since_version == 0:
                raise
        # The delta was refused whole: ask for the full tree once.
        cache.reset()
        return self._observe_tree_once(0, accept_synthetic=accept_synthetic)

    def _observe_tree_once(self, since_version: int, *, accept_synthetic: bool) -> TreeObservation:
        view = self._view
        options = protocol.ObserveOptions.ACCEPT_SYNTHETIC if accept_synthetic else 0
        self._conn._send(
            messages.encode_observe_tree(
                view.id, since_version=since_version, options=int(options)
            )
        )
        self._conn._run_until(
            lambda: view._trees or self._first_refusal(Verb.OBSERVE) is not None
        )
        refusal = self._first_refusal(Verb.OBSERVE)
        if not view._trees and refusal is not None:
            self._refusals.remove(refusal)
            raise refusal_error_by_code(
                refusal.verb, refusal.code, refusal.retry_after_ms, grant_id=self.id
            )
        return self._conn._verify_tree(
            view._trees.popleft(),
            view._tree_cache,
            since_version=since_version,
            accept_synthetic=accept_synthetic,
        )

    def _first_refusal(self, verb: Verb) -> RefusedEvent | None:
        for refusal in self._refusals:
            if refusal.verb == verb:
                return refusal
        return None


class Realm(_Proxy):
    """An authority-free realm address handle: it only lets you petition."""

    _interface = "vitrin_realm"

    def __init__(self, conn: "Connection", oid: int, name: str) -> None:
        super().__init__(conn, oid)
        self.name = name

    def _handle_event(self, event: Event) -> None:  # no events in version 1
        pass

    def request_grant(
        self,
        *,
        resource: str | None = None,
        verbs: int | Verb | Iterable[str | Verb] = (
            "observe",
            "actuate.pointer",
            "actuate.text",
        ),
        expiry_ms: int = 0,
        max_event_rate: int = 0,
        persistence: Persistence = Persistence.ONCE,
        flags: int = 0,
    ) -> Grant:
        """Petition for authority; mints grant + consent + three facets.

        ``resource`` is ``None`` for the whole realm, or ``"node:ID"`` for
        one node of the realm view's tree and its subtree, by the id
        ``observe_tree`` serves (P2.2.6): captures under it are blacked out
        outside the subtree, ``observe_tree`` serves only the subtree, and a
        pointer or text actuation outside it raises ``NotGranted`` at the
        barrier. A ``node:`` petition may name ``observe``,
        ``actuate.pointer`` and ``actuate.text`` only.

        Or ``"net:HOST:PORT"``, one outbound endpoint, for ``egress`` alone
        (P2.7.3): while the grant lives the realm's app may connect there
        through its realm's proxy address. ``"egress_template:NAME"`` asks
        for every endpoint of a list the operator wrote in ``realm.toml``
        (P2.7.5): one prompt that shows them all, and one grant. A name the
        realm has no list for resolves ``Unsupported``. A host name is looked
        up before the human is asked, and the grant reaches the addresses it
        led to then and no others (P2.7.4); one with no address, alone or on
        a list, resolves ``RealmUnavailable``. This SDK has no call that asks for a
        connected socket of the agent's own. ``egress`` over any other
        resource or beside another verb, any other verb over ``net:``, and
        any other selector resolve ``Unsupported``.

        The five new ids follow the multi-new_id rule by construction:
        allocated contiguously from the strictly-increasing watermark
        allocator, so they are distinct, increasing in argument order, and
        above the watermark.
        """
        conn = self._conn
        verb_bits = _parse_verbs(verbs)
        # Peek at the ids and encode *before* committing anything: an
        # encode-time ValueError (over-bound resource, out-of-u32-range
        # expiry/rate/flags) is a pure client-side bug and must not burn
        # never-reusable watermark ids nor leave dead proxies registered.
        grant_id, consent_id, view_id, pointer_id, text_id = conn._peek_ids(5)
        request = messages.encode_request_grant(
            self.id,
            grant_id=grant_id,
            consent_id=consent_id,
            view_id=view_id,
            pointer_id=pointer_id,
            text_id=text_id,
            resource=resource,
            verbs=verb_bits,
            expiry_ms=expiry_ms,
            max_event_rate=max_event_rate,
            persistence=int(persistence),
            flags=flags,
        )
        conn._commit_ids(5)
        grant = Grant(conn, grant_id)
        grant.consent = _ConsentProxy(conn, consent_id, grant)
        grant._view = _ViewProxy(conn, view_id, grant)
        grant.pointer = PointerActuator(conn, pointer_id, grant)
        grant.text = TextActuator(conn, text_id, grant)
        for proxy in (grant, grant.consent, grant._view, grant.pointer, grant.text):
            conn._register(proxy)
        conn._send(request)
        return grant


class Connection:
    """One principal connection: handshake state machine + event dispatch."""

    def __init__(self, transport: Transport) -> None:
        self._transport = transport
        self._next_id = protocol.CLIENT_ID_MIN
        self._objects: dict[int, _Proxy] = {}
        self._done_cookies: set[int] = set()
        self._next_cookie = 1
        self._bound_identity: str | None = None
        self._attention_count = 0
        self._hello_sent = False
        self._realms: dict[str, Realm] = {}
        self._register(_HandshakeProxy(self, protocol.BOOTSTRAP_OBJECT_ID))

    # -- id allocation (watermark rule, conventions section 3.1) -----------

    def _peek_ids(self, count: int) -> list[int]:
        """The next ``count`` ids *without* advancing the watermark.

        Callers that can still fail client-side after seeing the ids (e.g.
        encode-time validation) peek first and commit only once the frame
        that names the ids is actually going onto the wire, so a pure
        client-side error never burns never-reusable ids.
        """
        if self._next_id + count - 1 > protocol.CLIENT_ID_MAX:
            raise ObjectIdsExhausted(
                "client object ids exhausted (watermark reached 0xfeffffff)"
            )
        return list(range(self._next_id, self._next_id + count))

    def _commit_ids(self, count: int) -> None:
        """Advance the watermark over ids previously peeked."""
        self._next_id += count

    def _allocate_ids(self, count: int) -> list[int]:
        """Allocate ``count`` strictly-increasing ids; never reused.

        The SDK enforces the watermark itself rather than relying on the
        server to catch bugs: ids only ever move forward, and running past
        0xfeffffff raises :class:`ObjectIdsExhausted` locally.
        """
        ids = self._peek_ids(count)
        self._commit_ids(count)
        return ids

    def _allocate_id(self) -> int:
        return self._allocate_ids(1)[0]

    def _register(self, proxy: _Proxy) -> None:
        self._objects[proxy.id] = proxy

    # -- transport plumbing -------------------------------------------------

    def _send(self, frame: bytes) -> None:
        self._transport.send_frame(frame)

    def _die_contract(self, reason: str) -> NoReturn:
        self._transport.close()
        raise ServerContractViolation(reason)

    def _dispatch_one(self) -> None:
        """Read exactly one frame and route it.

        Events addressed to an object this connection does not know are
        tolerated and discarded (their fd closed) per the tolerate-events-
        to-dead-objects rule — safe forever because ids are never reused.
        A fatal ``vitrin_handshake.error`` closes the connection and raises
        its typed :class:`FatalError` subclass.
        """
        object_id, opcode, payload, fd = self._transport.recv_frame()
        proxy = self._objects.get(object_id)
        if proxy is None:
            if fd is not None:
                os.close(fd)
            return
        try:
            event = messages.decode_event(proxy._interface, opcode, payload, fd)
        except ServerContractViolation:
            if fd is not None:
                os.close(fd)
            self._transport.close()
            raise
        if isinstance(event, ErrorEvent):
            self._transport.close()
            raise fatal_error_by_code(event.object_id, event.code, event.message)
        proxy._handle_event(event)

    def _run_until(self, predicate: Callable[[], bool]) -> None:
        while not predicate():
            self._dispatch_one()

    def _barrier(self, grant: Grant | None = None) -> None:
        """The sync/done barrier idiom (conventions section 6.4).

        Sends ``sync`` and reads the ordered stream until its ``done`` —
        always consuming the ``done``, so a refused barrier leaks no cookie
        state. When ``grant`` is given, every refusal queued on that grant
        by the time the ``done`` arrives raises the typed exception: each
        one was necessarily caused by a request sent before the sync
        (possibly an earlier ``flush=False`` actuation or a refusal
        coalesced into this window, not only the immediately preceding
        call). The oldest refusal becomes the exception; the rest of the
        drained window is attached via ``add_note`` — still one round trip,
        since the ``done`` was already in flight behind the refusals.
        """
        cookie = self._next_cookie
        self._next_cookie = self._next_cookie + 1 & 0xFFFFFFFF
        self._send(messages.encode_sync(cookie))
        self._run_until(lambda: cookie in self._done_cookies)
        self._done_cookies.discard(cookie)
        if grant is not None and grant._refusals:
            first = grant._refusals.popleft()
            # The refused event is dispatched on the grant object, so grant.id
            # is the id it names — carried into the exception for debugging
            # (P1.8.3: "exceptions carry the protocol error payload").
            exc = refusal_error_by_code(
                first.verb, first.code, first.retry_after_ms, grant_id=grant.id
            )
            while grant._refusals:
                extra = grant._refusals.popleft()
                exc.add_note(
                    f"also refused in the same barrier window: verb {extra.verb}, "
                    f"code {extra.code}, retry_after_ms {extra.retry_after_ms}"
                )
            raise exc

    # -- handshake (P1.1.3 state machine, client side) ----------------------

    def hello(
        self,
        *,
        identity: str,
        credential_type: str = "static-token",
        credential: str = "",
        version: int = protocol.PROTOCOL_VERSION,
    ) -> "Connection":
        """Authenticate: send ``hello`` and block until ``bound`` or death.

        ``hello`` is legal exactly once per connection; the SDK enforces
        that client-side. Failure raises the typed fatal exception the
        server chose: :class:`VersionUnsupported` when the offered version
        is above the server's maximum, :class:`AuthFailed` on any
        credential rejection (deliberately cause-uniform on the wire).
        """
        if self._hello_sent:
            raise RuntimeError("hello is legal exactly once per connection")
        principal_id = self._allocate_id()
        self._register(_PrincipalProxy(self, principal_id))
        self._hello_sent = True
        self._send(
            messages.encode_hello(
                version=version,
                principal_id=principal_id,
                identity=identity,
                credential_type=credential_type,
                credential=credential,
            )
        )
        self._principal_id = principal_id
        self._run_until(lambda: self._bound_identity is not None)
        return self

    @property
    def identity(self) -> str:
        """The verifier-canonical principal identity (post-``bound``)."""
        if self._bound_identity is None:
            raise RuntimeError("connection is not bound yet")
        return self._bound_identity

    @property
    def bound(self) -> bool:
        return self._bound_identity is not None

    @property
    def attention_count(self) -> int:
        """How many ``vitrin_principal.attention`` events have arrived.

        The human pressed the compositor's own attention key. The event
        confers **nothing** — it says the human's hand is off the app they are
        in, which for a short window stops the server refusing this
        principal's layout requests ``preempted``. Only principals holding a
        live layout grant receive it at all.

        Exposed as a count rather than a callback on purpose: a callback would
        invite a client to *start* work on the press, and the window is not
        promised to any one recipient. Send the request you already staged and
        show the ``Preempted`` refusal if you lost the race.
        """
        return self._attention_count

    # -- steady-state API ---------------------------------------------------

    def _require_bound(self) -> None:
        if self._bound_identity is None:
            raise RuntimeError("connection is not bound (call hello first)")

    def get_realm(self, name: str = "realm-0") -> Realm:
        """Mint an address handle for a realm (structural: no reply).

        Handles are cached per name: minting is cheap but ids are never
        reused, so re-addressing the same realm reuses the handle.
        """
        self._require_bound()
        cached = self._realms.get(name)
        if cached is not None:
            return cached
        realm_id = self._allocate_id()
        realm = Realm(self, realm_id, name)
        self._register(realm)
        self._send(messages.encode_get_realm(self._principal_id, realm_id=realm_id, name=name))
        self._realms[name] = realm
        return realm

    def request_grant(
        self,
        *,
        realm: str = "realm-0",
        resource: str | None = None,
        verbs: int | Verb | Iterable[str | Verb] = (
            "observe",
            "actuate.pointer",
            "actuate.text",
        ),
        expiry_ms: int = 0,
        max_event_rate: int = 0,
        persistence: Persistence = Persistence.ONCE,
        flags: int = 0,
    ) -> Grant:
        """Convenience mirroring PRD section 18: address a realm and petition."""
        return self.get_realm(realm).request_grant(
            resource=resource,
            verbs=verbs,
            expiry_ms=expiry_ms,
            max_event_rate=max_event_rate,
            persistence=persistence,
            flags=flags,
        )

    def sync(self, grant: Grant | None = None) -> None:
        """A barrier round trip: returns once all prior requests are
        processed and their events delivered (petition resolution excepted).

        Pass ``grant`` to surface that grant's refusals as typed exceptions
        — the pattern for a batch of ``flush=False`` actuations bounded by
        one barrier. Without it, refusals stay queued on their grant and
        surface at that grant's next barrier.
        """
        self._require_bound()
        self._barrier(grant)

    # -- designation (the powerbox) -----------------------------------------

    def request_file(
        self, grant: Grant, *, write: bool = False
    ) -> DesignatedEvent | PowerboxRefusedEvent:
        """Ask the human to designate one file; block until they answer.

        Reply-bearing, and the wait is **human-long**: this raises the
        core-drawn picker and returns when the human has chosen, dismissed it,
        or let it expire. It names no file and cannot — the path never crosses
        the wire in either direction, which is the whole security property of a
        powerbox rather than an economy. There is no filter, no starting
        directory and no hint argument either: each would be an agent-supplied
        string steering what the human sees in a window the human is meant to
        trust. An agent holding `designate.file` holds authority to **ask**,
        never authority over any file it can name.

        Returns one of two values, never coalesced and never both:

        * :class:`~vitrin_os.messages.DesignatedEvent` — the human chose. Read
          its docstring before using ``fd``: **the descriptor is yours to
          close** (``os.close(event.fd)``, the only resource this SDK ever
          hands you), **``name`` is display-only and there is no path to be
          had**, and **your copy and the realm's share one file offset**, so a
          read by one moves the other's cursor.
        * :class:`~vitrin_os.messages.PowerboxRefusedEvent` — the ask was
          admitted and produced no descriptor (the human cancelled, the card
          expired, the core would not designate what they chose, or no card
          could be raised). **This is not an exception and is not raised**: a
          human declining to hand over a file is the system working, and an
          agent that treated it as an error would be treating the human as a
          fault. Asking again later is legal.

        ``write`` selects which picker the human sees: ``False`` an open
        dialog, ``True`` one that also offers to create. It is what the ask is
        **for**, never what you get — the human may narrow it, and the
        answer's ``mode`` carries the effective access that was approved. A
        ``request_file(write=True)`` answered
        :attr:`~vitrin_os.protocol.DesignationMode.READ` is an **approval**,
        not a refusal, and a caller that treats a narrowed mode as failure will
        discard a file the human deliberately handed over read-only.

        The third terminal, ``refused(designate_file, …)``, is the enforcement
        chokepoint declining the ask before anything reached the human, and it
        *is* raised — as the typed
        :class:`~vitrin_os.errors.GrantRefused` subclass, exactly like every
        other refused use of a grant. That is the split worth keeping: the
        chokepoint decides whether this grant may ask, the human decides what
        to designate, and collapsing the two would make "the human said no"
        indistinguishable from "your grant expired".

        **There is deliberately no client-side timeout, and none may be
        added.** The core already bounds the wait on the deployment's own
        deadline and answers ``timed_out``; a second timeout here would race
        that one and could abandon a descriptor the core was about to deliver,
        leaking it for the life of the connection. Nothing else in this
        connection is served while this blocks — the SDK is single-threaded by
        design — so a client that must stay responsive should ask on a
        connection of its own.

        Do **not** pipeline designation asks. The protocol permits it and
        records that the reference core does not yet keep the request-order
        pairing rule for them (an admitted ask's terminal is owed across human
        time while a later ask's "busy" is answered inside its own dispatch
        turn), so terminals can arrive out of order and the refusal terminal
        carries no designation id to re-pair them with. This method is
        blocking, which is one ask at a time by construction.
        """
        self._require_bound()
        facet = grant._powerbox_facet()
        mode = DesignationMode.READ_WRITE if write else DesignationMode.READ
        return self._designate(
            grant, facet, messages.encode_request_file(facet.id, mode=int(mode))
        )

    def request_dir(self, grant: Grant) -> DesignatedEvent | PowerboxRefusedEvent:
        """Ask the human to designate one directory subtree; block until they
        answer.

        Identical to :meth:`request_file` in every respect its docstring
        describes — terminals, ordering, the typed chokepoint refusal, the
        absence of a client-side timeout, and the three things the answer's
        descriptor obliges you to know — with three differences.

        **Only this agent receives it.** A file reaches the realm's app as
        well; a directory never does, because an app holding a descriptor of a
        host directory could follow ``..`` out of its realm. So there is no
        second holder and no shared offset either.

        **A subtree is ONE descriptor, not a batch.** What arrives is a single
        directory fd, and you walk it with the kernel's own ``openat``
        (``os.open(name, …, dir_fd=fd)``). The descriptor names the subtree and
        does not confine you to it: a name containing ``..``, an absolute name
        or a symlink inside it leads out, so do not pass it names you did not
        choose.

        **There is no ``write`` argument, deliberately.** A subtree picker has
        one chrome, so a mode here would steer nothing while putting the widest
        ask this verb can make — read-write over a whole subtree — in the least
        visible place. The human's tick in the picker decides it, and the
        answer's ``mode`` carries what they approved.
        """
        self._require_bound()
        facet = grant._powerbox_facet()
        return self._designate(grant, facet, messages.encode_request_dir(facet.id))

    def _designate(
        self, grant: Grant, facet: _PowerboxFacet, request: bytes
    ) -> DesignatedEvent | PowerboxRefusedEvent:
        """Send one ask and read the ordered stream until its one terminal.

        The same shape as :meth:`Grant.launch` and :meth:`Grant.observe` — wait
        for either the facet's own terminal or a chokepoint refusal of this
        grant's `designate_file` — with the one difference that the facet's
        refusal is a *value* here rather than an exception, because it is the
        human's answer and not an authority verdict.

        The caller has already checked `bound` and minted the facet: the mint
        puts a frame on the wire, so it must not happen on an unbound
        connection either.
        """
        self._send(request)
        # Counted after the send, not before: a send that raises has killed the
        # transport (a partial write leaves the framed stream indeterminate, so
        # it is never reused), and nothing is owed on a connection that is gone.
        facet._owed += 1
        self._run_until(
            lambda: facet._terminals
            or grant._first_refusal(Verb.DESIGNATE_FILE) is not None
        )
        refusal = grant._first_refusal(Verb.DESIGNATE_FILE)
        if not facet._terminals and refusal is not None:
            grant._refusals.remove(refusal)
            facet._owed -= 1
            raise refusal_error_by_code(
                refusal.verb, refusal.code, refusal.retry_after_ms, grant_id=grant.id
            )
        facet._owed -= 1
        return facet._terminals.popleft()

    # -- frame contract (vitrin_view.frame_ready memfd contract) ------------

    def _verify_frame(self, event: FrameReadyEvent) -> Frame:
        """Verify the frame_ready memfd contract, then materialize the frame.

        The receiver SHOULD verify size and seals so immutability is
        client-provable; a violating frame is a *server* protocol violation
        (never attributed to the grant): discard, close the fd, and close
        the connection (the IDL permits closing; this SDK always does).
        All arithmetic is exact — Python integers are unbounded, so the
        no-32-bit-wraparound requirement holds trivially. A verified frame
        is materialized close-after-copy (:meth:`Frame._from_fd`): the fd
        is read once and closed before ``observe()`` returns.
        """
        fd = event.fd
        try:
            if event.flags != 0:
                raise ServerContractViolation(
                    f"nonzero frame flags {event.flags:#x} in version 1"
                )
            if event.width == 0 or event.height == 0:
                raise ServerContractViolation("zero frame dimension")
            if event.format != Format.XRGB8888:
                raise ServerContractViolation(
                    f"unexpected capture format {event.format:#x} "
                    "(version 1 always announces xrgb8888)"
                )
            if event.stride != event.width * 4:
                raise ServerContractViolation(
                    f"stride {event.stride} != width * 4 ({event.width * 4})"
                )
            actual_size = os.fstat(fd).st_size
            expected_size = event.stride * event.height
            if actual_size != expected_size:
                raise ServerContractViolation(
                    f"memfd size {actual_size} != stride * height {expected_size}"
                )
            seals = fcntl.fcntl(fd, fcntl.F_GET_SEALS)
            required = protocol.REQUIRED_FRAME_SEALS
            if seals & required != required:
                raise ServerContractViolation(
                    f"memfd seals {seals:#x} lack the required "
                    f"SHRINK|GROW|WRITE|SEAL set {required:#x}"
                )
        except ServerContractViolation:
            os.close(fd)
            self._transport.close()
            raise
        return Frame._from_fd(
            fd,
            format=Format(event.format),
            width=event.width,
            height=event.height,
            stride=event.stride,
        )

    # -- tree contract (vitrin_view.tree_ready) -----------------------------

    def _verify_tree(
        self,
        event: TreeReadyEvent,
        cache: TreeCache,
        *,
        since_version: int,
        accept_synthetic: bool,
    ) -> TreeObservation:
        """Verify what the core owes about a tree, then decode the payload
        into ``cache``: whole, or as a delta against the tree it holds.

        Two parties, two sanctions. The memfd and the ``tree_ready``
        arguments are the **core's**: a fresh copy sealed against shrinking,
        growing and writing, exactly ``size`` bytes, within the 16 MiB bound,
        flags this observer can read, and the empty tree at version 0. A
        breach is a :class:`ServerContractViolation` and closes the
        connection, as a bad frame does. The payload's bytes are the
        **shim's**, served unparsed (E2.1): a payload that is not
        well-formed raises :class:`MalformedTree` and the connection lives.
        The fd is closed on every path.
        """
        fd = event.fd
        try:
            unknown = event.flags & ~protocol.TREE_FLAGS_MASK
            if unknown:
                raise ServerContractViolation(f"tree_ready sets undefined flags {unknown:#x}")
            delta = bool(event.flags & TreeFlags.DELTA)
            if delta and since_version == 0:
                # Resync trigger 1 is unconditional: since_version 0 is
                # answered with a full tree.
                raise ServerContractViolation(
                    "tree_ready is flagged delta, but this observer asked with "
                    "since_version 0 and holds no tree to apply it to"
                )
            if since_version and event.version < since_version:
                raise ServerContractViolation(
                    f"tree_ready version {event.version} is older than the version "
                    f"{since_version} this view object was already served"
                )
            if event.flags & TreeFlags.SYNTHETIC and not accept_synthetic:
                raise ServerContractViolation(
                    "tree_ready is flagged synthetic, but this observer did not "
                    "ask with accept_synthetic"
                )
            payload = _read_sealed(fd, event.size, "tree_ready")
            if not delta and event.version == 0 and payload != _EMPTY_TREE:
                raise ServerContractViolation(
                    "tree_ready version 0 means no tree is stored, but the "
                    "payload is not the empty tree"
                )
        except ServerContractViolation:
            self._transport.close()
            raise
        finally:
            os.close(fd)
        if delta:
            tree = cache.take_delta(payload, event.version, accept_synthetic=accept_synthetic)
            return TreeObservation(
                tree, event.version, cache, base_version=since_version, size=event.size
            )
        tree = cache.take_full(payload, event.version, accept_synthetic=accept_synthetic)
        return TreeObservation(tree, event.version, cache, size=event.size)

    def _take_payload(self, fd: int, size: int, what: str) -> bytes:
        """The bytes of a tree memfd the core owes, and the end of ``fd``. One
        that is not what it owes closes the connection."""
        try:
            return _read_sealed(fd, size, what)
        except ServerContractViolation:
            self._transport.close()
            raise
        finally:
            os.close(fd)

    # -- lifecycle ----------------------------------------------------------

    @property
    def closed(self) -> bool:
        return self._transport.closed

    def close(self) -> None:
        self._transport.close()

    def __enter__(self) -> "Connection":
        return self

    def __exit__(self, *exc_info: object) -> None:
        self.close()


# The empty tree's whole payload: the header with node_count and root 0
# (docs/protocol/12-semantic-nodes.md), which is what a view with no stored
# tree serves at version 0.
_EMPTY_TREE = protocol.TREE_MAGIC + bytes([1, 0, 0, 0]) + bytes(8)


def _read_sealed(fd: int, size: int, what: str) -> bytes:
    """Read the tree payload the event ``what`` says is ``size`` bytes, once the
    memfd is what the core owes: that size, within the bound, and immutable."""
    if size > protocol.MAX_TREE_BYTES:
        raise ServerContractViolation(
            f"{what} size {size} is over the {protocol.MAX_TREE_BYTES}-byte bound"
        )
    actual_size = os.fstat(fd).st_size
    if actual_size != size:
        raise ServerContractViolation(f"tree memfd size {actual_size} != {what} size {size}")
    seals = fcntl.fcntl(fd, fcntl.F_GET_SEALS)
    required = protocol.REQUIRED_TREE_SEALS
    if seals & required != required:
        raise ServerContractViolation(
            f"tree memfd seals {seals:#x} lack the required "
            f"SHRINK|GROW|WRITE set {required:#x}"
        )
    return _read_whole(fd, size)


def _read_whole(fd: int, size: int) -> bytes:
    """Read exactly ``size`` bytes from the start of ``fd`` (positional reads)."""
    chunks: list[bytes] = []
    offset = 0
    while offset < size:
        chunk = os.pread(fd, size - offset, offset)
        if not chunk:
            raise ServerContractViolation(f"tree memfd ended at byte {offset}, expected {size}")
        chunks.append(chunk)
        offset += len(chunk)
    return b"".join(chunks)


def connect(
    path: str | os.PathLike[str],
    *,
    identity: str,
    credential_type: str = "static-token",
    credential: str = "",
    version: int = protocol.PROTOCOL_VERSION,
    timeout: float | None = None,
) -> Connection:
    """Connect to a core socket and complete the credential handshake.

    Returns a bound :class:`Connection`. Raises the typed fatal exception
    (:class:`AuthFailed`, :class:`VersionUnsupported`, ...) if the server
    refuses the handshake; the socket is closed in every failure path.
    """
    transport = Transport.connect_unix(path, timeout=timeout)
    conn = Connection(transport)
    try:
        conn.hello(
            identity=identity,
            credential_type=credential_type,
            credential=credential,
            version=version,
        )
    except BaseException:
        transport.close()
        raise
    # The timeout governs connect + handshake only. Steady-state blocking
    # calls must never trip it: await_consent waits on an unbounded human
    # consent delay, and a timeout escaping mid-sendall would leave the
    # framed stream indeterminate.
    transport.settimeout(None)
    return conn
