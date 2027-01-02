# SPDX-License-Identifier: Apache-2.0
"""Typed exception hierarchy for the Vitrin OS Python SDK.

P1.8.1 skeleton, fleshed out ergonomically in P1.8.3. The wire-to-exception
mapping is normative and exhaustive per docs/protocol/00-conventions.md:

- Section 5.2: every fatal ``vitrin_handshake.error`` code maps to exactly
  one :class:`FatalError` subclass (the connection is dead afterwards).
- Section 5.3: every ``vitrin_grant.resolved`` outcome other than
  ``granted`` maps to exactly one :class:`GrantResolutionError` subclass,
  and every ``vitrin_grant.refused`` code maps to exactly one
  :class:`GrantRefused` subclass (both recoverable: the connection lives).

Exhaustiveness is asserted at import time at the bottom of this module, so
a protocol enum growing without a matching exception class fails loudly.

Every :class:`GrantRefused` subclass also says what to *do* about it, for a
caller that is a language model rather than a programmer: ``guidance`` is a
short imperative instruction and ``retryable`` says whether a program may
retry the same use on its own. ``tests/test_refusal_guidance.py`` holds every
entry of the IDL's ``vitrin_grant.refusal`` enum to both, so an appended code
cannot ship without them.

Client-side *programming* errors (a string over its documented bound, a
forbidden control character in ``type()``, zero verbs in a petition) raise
plain :class:`ValueError` before any bytes hit the wire: a correct client
never emits fatal traffic, so those are bugs in the caller, not wire
conditions.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, ClassVar

if TYPE_CHECKING:
    from .tree import Bounds

__all__ = [
    "VitrinError",
    "ConnectionClosed",
    "ServerContractViolation",
    "ObjectIdsExhausted",
    "MalformedTree",
    "AmbiguousMatch",
    "NodeInvalidated",
    "StaleCursor",
    "RevealFailed",
    "RowsUnavailable",
    "RowsTimedOut",
    "RowsBusy",
    "RowsFailed",
    "FatalError",
    "InvalidObject",
    "InvalidOpcode",
    "InvalidArgument",
    "Oversized",
    "FdViolation",
    "PreHandshake",
    "VersionUnsupported",
    "AuthFailed",
    "InternalError",
    "ResourceExhausted",
    "GrantResolutionError",
    "GrantDenied",
    "ConsentTimeout",
    "RealmUnavailable",
    "GrantUnsupported",
    "Busy",
    "LayoutHeld",
    "GrantRefused",
    "NotGranted",
    "GrantExpired",
    "Revoked",
    "RateLimited",
    "Preempted",
    "ConsentHeld",
    "NoSurface",
    "OperationFailed",
    "AtCapacity",
    "fatal_error_by_code",
    "resolution_error_by_outcome",
    "refusal_error_by_code",
    "rows_error_by_reason",
]


class VitrinError(Exception):
    """Base class of every exception raised by the vitrin_os SDK."""


class ConnectionClosed(VitrinError):
    """The connection is gone: EOF from the server, or use after close."""


class ServerContractViolation(VitrinError):
    """The *server* violated the protocol contract.

    Unframeable bytes, an event with a wrong fd count, an unknown opcode on
    a known object, a second ``resolved`` on one grant, or a ``frame_ready``
    frame that breaks the memfd contract (wrong size, missing seals, zero
    dimension, bad stride, nonzero flags in version 1). Version 1 has no
    client-to-server error channel by design, so the client's only sanction
    is disconnecting; the SDK closes the connection before raising this.
    """


class ObjectIdsExhausted(VitrinError):
    """The client-side id allocator ran out of ``[2, 0xfeffffff]``.

    The watermark rule (conventions section 3.1) makes ids strictly
    increasing and never reused; the SDK enforces the bound itself rather
    than letting the server kill the connection with ``resource_exhausted``.
    """


class MalformedTree(VitrinError):
    """A semantic tree payload that is not well-formed ``canonical_v1``.

    Raised by :func:`vitrin_os.tree.decode_tree`, by
    :class:`~vitrin_os.tree.TreeCache` for a delta it refuses whole (the held
    tree is unchanged), and by :meth:`~vitrin_os.client.Grant.observe_tree`
    for the payload it received; that one resyncs a refused delta with a full
    tree first. :meth:`~vitrin_os.client.Grant.rows` raises it for rows that
    are not the ones it asked for, or not marked as not drawn.
    The message names the rule of docs/protocol/12-semantic-nodes.md the
    payload broke. The whole payload is rejected: there is no partial tree
    and no "best effort" (fail closed).

    **The connection lives**, which is why this is not a
    :class:`ServerContractViolation`. The core stores and serves a tree
    without parsing it (E2.1), so the payload's bytes are the bytes the
    realm's shim committed, and a malformed one is the confined side's
    fault, not the core's. Closing the agent's connection over it would
    hand any app a way to cut off every agent observing it. What the core
    itself owes about a tree, the sealed memfd of the stated size and the
    ``tree_ready`` arguments, is still checked and still closes the
    connection when it fails.
    """


class AmbiguousMatch(VitrinError, LookupError):
    """``find`` matched more than one node and was not told which one.

    Fail-closed ambiguity: a lookup that could mean two elements must not
    quietly pick one, because an agent that acts on the wrong element acts
    with the human's authority all the same. Narrow the lookup (add the
    role, or the name), or pass ``nth=`` to say which match in document
    order is meant. ``matches`` holds every candidate, in document order.
    """

    def __init__(self, message: str, matches: tuple[object, ...]) -> None:
        super().__init__(message)
        self.matches = matches


class PartialSearch(UserWarning):
    """A lookup matched nothing in a tree that does not hold everything.

    A **warning**, not an error: ``find`` and ``find_all`` still return
    ``None`` and ``[]``, and issue this through :mod:`warnings` when the tree
    they searched is known to lack rows or nodes, so "there is no such row"
    and "the row is not in the tree" do not look alike. ``lists`` holds the
    nodes that lack some, in document order: those of
    :attr:`~vitrin_os.tree.Tree.partial` that were searched, so with
    ``within=`` only that node and what is below it.

    **What to do:** scroll one of the lists named and observe again, or read
    ``tree.partial`` before taking ``None`` for an answer.
    """

    def __init__(self, message: str, lists: tuple[object, ...]) -> None:
        super().__init__(message)
        self.lists = lists


class NodeInvalidated(VitrinError, LookupError):
    """A node an agent holds is not in the view's tree any more.

    Raised by :class:`~vitrin_os.tree.NodeRef` when the node it names was
    removed between two observations (P2.2.5): the element is gone, and the
    SDK does not answer with whatever now stands where it was. A node that
    only moved, was restyled or was renamed is still the same node and
    resolves, with its new geometry. ``node_id`` is the id held and
    ``version`` the tree version it was looked up in.

    **What to do:** observe again and look the element up afresh
    (``find``), and treat that as a new decision, not a retry of the old one.
    An agent that acts on "whatever is there now" acts with the human's
    authority on an element it never chose.
    """

    def __init__(self, message: str, *, node_id: int, version: int) -> None:
        super().__init__(message)
        self.node_id = node_id
        self.version = version


class StaleCursor(VitrinError):
    """The next page was asked of another tree than the last one came from.

    Raised by :meth:`~vitrin_os.tree.Tree.outline` for an ``after`` and by
    :meth:`~vitrin_os.tree.Tree.text` for a ``next_line`` that came from
    another tree version (P2.2.10). What is on the page after that one may
    have moved, so going on could skip a line or read one twice, with nothing
    to show for it.

    **What to do:** read all the pages from one observation: its tree does not
    change, however long the reading takes. To read what is there now,
    observe again and start at the first page.
    """


class StaleEpoch(VitrinError):
    """A node-addressed act was not performed: its target is not as observed.

    Raised by :meth:`~vitrin_os.client.Grant.actuate` when the core answered
    ``vitrin_grant.stale`` (PRD Doc 2 §18 step 5): the grant authorized the act,
    and the compare-and-swap found the node changed since ``expected_epoch``
    (moved, disabled, hidden, its text edited, reparented, renamed, its row or
    dialog showing something else, gone), or **in transition** (mid-animation, its bounds not final), or offering the act
    nothing (no point of it in the view to click; not the one focused node to
    type into). Nothing of the act was delivered. It is **not** a
    :class:`GrantRefused`: the grant is fine, the observation is old.

    ``current_epoch`` is the view's epoch when the act was judged: what an
    observation now would carry. ``retry_after_epoch`` is 0, or for a node in
    transition the epoch the core expects it to settle at (P2.3.4), an
    estimate, always above ``current_epoch``; :attr:`in_transition` says which.
    ``node_id``, ``expected_epoch`` and ``verb`` say which act it was.

    **actuate does not retry** (P2.3.6). A retry loop in here would hide the
    very number the epoch design is measured by, and turn a false reject into
    a latency nobody sees. Observe again, find the element afresh, and decide:
    which is what the PRD's own pseudocode does. The one exception is the ask of
    :meth:`~vitrin_os.client.Grant.reveal` for a node in transition.
    """

    guidance: ClassVar[str] = (
        "The element changed since you observed it, or it is still moving. "
        "Observe again (when retry_after_epoch is nonzero, until the view's "
        "epoch has reached it or the element is no longer in transition), "
        "find the element afresh, and decide again; do not repeat the old "
        "act unchanged."
    )
    retryable: ClassVar[bool] = False

    def __init__(
        self,
        *,
        verb: int,
        node_id: int,
        expected_epoch: int,
        current_epoch: int,
        retry_after_epoch: int,
        grant_id: int = 0,
    ) -> None:
        how = (
            f"in transition, expected to settle at epoch {retry_after_epoch}"
            if retry_after_epoch
            else "not as observed"
        )
        super().__init__(
            f"grant {grant_id}: node {node_id} observed at epoch {expected_epoch} is {how}; "
            f"the view is at epoch {current_epoch} (verb {verb})"
        )
        self.verb = verb
        self.node_id = node_id
        self.expected_epoch = expected_epoch
        self.current_epoch = current_epoch
        self.retry_after_epoch = retry_after_epoch
        self.grant_id = grant_id

    @property
    def in_transition(self) -> bool:
        """Whether the core said the node is mid-move (``retry_after_epoch`` set)."""
        return self.retry_after_epoch != 0


class RevealFailed(VitrinError):
    """A node could not be brought into view, and nothing was clicked.

    Raised by :meth:`~vitrin_os.client.Grant.reveal` and
    :meth:`~vitrin_os.client.Grant.click` (P2.3.9) when the app was asked to
    show the node and did not, and turning the wheel did not bring it into
    view either, within the call's timeout. ``node_id`` is the node,
    ``version`` the version of the last tree looked at, and ``bounds`` where
    that tree has the node (``None`` when it gives no rectangle).

    The view may well have scrolled on the way: what was tried is not undone.
    It is not a :class:`GrantRefused`: the core refused nothing.
    """

    guidance: ClassVar[str] = (
        "The app did not bring this element into view, and scrolling did not "
        "either. Nothing was clicked. Observe again: the element may need "
        "another way in (open its section, use a search field or the "
        "keyboard). Do not repeat the same call unchanged."
    )
    retryable: ClassVar[bool] = False

    def __init__(self, *, node_id: int, version: int, bounds: Bounds | None) -> None:
        where = (
            "has no bounds"
            if bounds is None
            else f"is at {bounds.x},{bounds.y} ({bounds.width}x{bounds.height})"
        )
        super().__init__(
            f"node {node_id} could not be brought into view: at version {version} it {where}, "
            "after the app was asked to show it and the wheel was turned"
        )
        self.node_id = node_id
        self.version = version
        self.bounds = bounds


class RowsUnavailable(VitrinError):
    """An app was asked for rows it has not drawn, and none came (P2.5.7).

    Raised by :meth:`~vitrin_os.client.Grant.rows`, as one of the subclasses:
    the use was admitted and the app offers its rows, so there is something to
    wait for or to report. Nothing on screen moved, and the grant, the view
    and the connection are as they were. An app that offers no rows raises
    nothing: the list is then read by turning the wheel over it.

    ``node_id`` is the list, and ``first`` and ``count`` what was asked for
    when it failed. It is not a :class:`GrantRefused`: no authority was
    withheld.
    """

    REASON: ClassVar[int]  # set on each subclass
    WHAT: ClassVar[str]
    guidance: ClassVar[str]
    retryable: ClassVar[bool]

    def __init__(self, *, node_id: int, first: int, count: int) -> None:
        super().__init__(
            f"rows {first} to {first + count - 1} of node {node_id} did not come: {self.WHAT}"
        )
        self.node_id = node_id
        self.first = first
        self.count = count


class RowsTimedOut(RowsUnavailable):
    """The app did not answer in time, or still owes an answer that ran out.

    ``retryable`` is ``False`` because the core asks such an app nothing more
    until it has answered, and says ``timed_out`` at once: a loop would spin.
    """

    REASON = 2
    WHAT = "the app did not answer in time"
    guidance = (
        "The app was asked for these rows and did not answer in time; it may be "
        "busy or hung. Nothing on screen moved. Until it answers, asking again "
        "fails at once. Do something else and ask once more later, or read the "
        "list on screen with find_row, which turns the wheel."
    )
    retryable = False


class RowsBusy(RowsUnavailable):
    """Too many requests for rows are unanswered, on this connection or on the
    view, and the app was asked nothing."""

    REASON = 3
    WHAT = "too many requests for rows are unanswered on this connection or view"
    guidance = (
        "Too many requests for rows of this app are waiting for an answer. "
        "Nothing was asked. Wait a moment and call again."
    )
    retryable = True


class RowsFailed(RowsUnavailable):
    """The core failed while it carried the request out."""

    REASON = 5
    WHAT = "the core failed on its own side"
    guidance = (
        "The core failed on its own side. Not your fault, not the app's and not "
        "a permission problem; retry once, then report rather than loop."
    )
    retryable = False


_ROWS_BY_REASON: dict[int, type[RowsUnavailable]] = {
    cls.REASON: cls for cls in (RowsTimedOut, RowsBusy, RowsFailed)
}


def rows_error_by_reason(
    reason: int, *, node_id: int, first: int, count: int, version: int
) -> RowsUnavailable | NodeInvalidated | None:
    """The typed error for one ``rows_unavailable`` event: ``None`` for
    ``not_offered`` (1), which is no error, and :class:`NodeInvalidated`, with
    the tree ``version`` the node was seen in, for ``gone`` (4)."""
    if reason == 1:
        return None
    if reason == 4:
        return NodeInvalidated(
            f"node {node_id}, seen in the tree at version {version}, is gone: the app "
            "could not be asked for its rows",
            node_id=node_id,
            version=version,
        )
    cls = _ROWS_BY_REASON.get(reason)
    if cls is None:
        raise ServerContractViolation(f"server sent unknown rows_failure {reason}")
    return cls(node_id=node_id, first=first, count=count)


# ---------------------------------------------------------------------------
# Fatal errors — vitrin_handshake.error, conventions section 5.2.
# ---------------------------------------------------------------------------


class FatalError(VitrinError):
    """A fatal ``vitrin_handshake.error`` event arrived; the connection died.

    Attributes mirror the event arguments: ``object_id`` is the object where
    the error occurred, ``code`` the numeric error enum value, and
    ``wire_message`` the free-form (never machine-parsed) debug text.
    """

    CODE: int  # set on each subclass

    def __init__(self, object_id: int, code: int, wire_message: str) -> None:
        super().__init__(
            f"fatal protocol error {self.__class__.__name__} (code {code}) "
            f"on object {object_id}: {wire_message}"
        )
        self.object_id = object_id
        self.code = code
        self.wire_message = wire_message


class InvalidObject(FatalError):
    """Unknown/foreign object id, watermark reuse, or multi-new_id violation."""

    CODE = 0


class InvalidOpcode(FatalError):
    """Opcode not defined for the interface at the negotiated version."""

    CODE = 1


class InvalidArgument(FatalError):
    """Argument decode failure (bad UTF-8, over-bound string, bad enum, ...)."""

    CODE = 2


class Oversized(FatalError):
    """Declared frame size below the header minimum, or a short payload."""

    CODE = 3


class FdViolation(FatalError):
    """Header fd count disagrees with the signature, or unsolicited fds."""

    CODE = 4


class PreHandshake(FatalError):
    """Traffic before a first ``hello`` on a principal connection."""

    CODE = 5


class VersionUnsupported(FatalError):
    """``hello`` offered a protocol version above the server's maximum."""

    CODE = 6


class AuthFailed(FatalError):
    """Credential rejected; the cause is never distinguished on the wire."""

    CODE = 7


class InternalError(FatalError):
    """Server-side failure that poisoned the connection."""

    CODE = 8


class ResourceExhausted(FatalError):
    """A documented per-connection resource bound was breached."""

    CODE = 9


_FATAL_BY_CODE: dict[int, type[FatalError]] = {
    cls.CODE: cls
    for cls in (
        InvalidObject,
        InvalidOpcode,
        InvalidArgument,
        Oversized,
        FdViolation,
        PreHandshake,
        VersionUnsupported,
        AuthFailed,
        InternalError,
        ResourceExhausted,
    )
}


def fatal_error_by_code(object_id: int, code: int, wire_message: str) -> FatalError:
    """Build the typed :class:`FatalError` for one ``error`` event.

    An unknown code is itself a server contract violation at either defined
    version (enum values are immutable, and both 1 and 2 define exactly these
    ten fatal codes — version 2 appended an interface, not an ``error``
    entry), so it raises rather than collapsing into a generic error.
    """
    cls = _FATAL_BY_CODE.get(code)
    if cls is None:
        raise ServerContractViolation(
            f"server sent unknown fatal error code {code} on object {object_id}"
        )
    return cls(object_id, code, wire_message)


# ---------------------------------------------------------------------------
# Petition outcomes — vitrin_grant.resolved, conventions section 5.3.
# ---------------------------------------------------------------------------


class GrantResolutionError(VitrinError):
    """The petition resolved with an outcome other than ``granted``."""

    OUTCOME: int  # set on each subclass

    def __init__(self) -> None:
        super().__init__(
            f"grant petition resolved {self.__class__.__name__} "
            f"(outcome {self.OUTCOME})"
        )
        self.outcome = self.OUTCOME


class GrantDenied(GrantResolutionError):
    """The human said no."""

    OUTCOME = 1


class ConsentTimeout(GrantResolutionError):
    """The consent prompt expired unanswered; petitioning again is legal."""

    OUTCOME = 2


class RealmUnavailable(GrantResolutionError):
    """What the petition names is not there.

    The realm was unknown, vacant, or closed while the petition was pending. Or,
    for an ``egress`` petition, the host its ``net:`` selector names has no
    address, or the deployment has no egress proxy to look it up.
    """

    OUTCOME = 3


class GrantUnsupported(GrantResolutionError):
    """In-range but refused by policy (durable rung, reserved flag, ...)."""

    OUTCOME = 4


class Busy(GrantResolutionError):
    """No prompt for this identity right now: its pending-petition admission cap
    was reached, or the human refused one of its prompts a moment ago. Wait
    before asking again; each refused prompt in a row makes the wait longer."""

    OUTCOME = 5


class LayoutHeld(GrantResolutionError):
    """`layout_arrange` is already held for this output, so this petition is not.

    Arrived with wire version 2. A **contention** answer decided at admission,
    not a refusal of the principal and not a consent decision: it never reaches
    a human, so it costs nothing to have asked. Distinct from :class:`Busy`,
    whose meaning is the consent-fatigue valve.

    Retrying once the holder's grant expires, is revoked, or its connection
    ends is legal — but there is no event that announces that moment, and the
    core says nothing else about arbitration, so a caller that retries is
    polling. Petitioning for `layout.focus` alone is not affected: only
    `layout.arrange` carries the single-holder rule.

    Here even on a deployment that serves no layout verb, for the reason every
    other defined-but-possibly-absent value is: an outcome this module could
    not map would raise :class:`ServerContractViolation`, which closes the
    connection — the exact failure the IDL defines a *recoverable* outcome to
    avoid.
    """

    OUTCOME = 6


_RESOLUTION_BY_OUTCOME: dict[int, type[GrantResolutionError]] = {
    cls.OUTCOME: cls
    for cls in (
        GrantDenied,
        ConsentTimeout,
        RealmUnavailable,
        GrantUnsupported,
        Busy,
        LayoutHeld,
    )
}


def resolution_error_by_outcome(outcome: int) -> GrantResolutionError:
    """Build the typed error for a non-``granted`` ``resolved`` outcome."""
    cls = _RESOLUTION_BY_OUTCOME.get(outcome)
    if cls is None:
        raise ServerContractViolation(
            f"server sent unknown resolved outcome {outcome}"
        )
    return cls()


# ---------------------------------------------------------------------------
# Use-time refusals — vitrin_grant.refused, conventions section 5.3.
# ---------------------------------------------------------------------------


class GrantRefused(VitrinError):
    """The enforcement chokepoint refused one use of a grant (recoverable).

    Carries the protocol error payload so a caller — or a log the exception
    propagated to, far from the call site — can act on it without parsing the
    message: ``grant_id`` (the ``vitrin_grant`` object the ``refused`` event was
    dispatched on), ``verb`` (which authority was exercised), ``code`` (the
    numeric reason, mirrored 1:1 by this exception's *type* — the human-readable
    reason), and ``retry_after_ms`` (nonzero only for :class:`RateLimited`).

    Two class attributes say what to do next, readable on the class or on a
    caught instance alike:

    ``guidance``
        One or two imperative sentences addressed to the agent, written to be
        handed to a language model verbatim (in a tool result, say). The type
        tells a programmer *why*; this tells a model *what to do*.
    ``retryable``
        ``True`` when a program may repeat the same use on its own, as often
        as it takes, after whatever wait ``guidance`` names. ``False`` means
        do not retry automatically: stop, yield, petition again, or report,
        as ``guidance`` says. A loop that reads only this flag must never
        spin, so the flag is the conservative half of the advice:
        :class:`OperationFailed` is ``False`` although its ``guidance``
        allows one retry, because a core that keeps failing has to be
        reported, not retried forever. It is advice about behaviour, not a
        claim that the core would refuse a retry: :class:`Preempted` is
        ``False`` because racing a human is wrong even when it would land.

    Both are set on every subclass and deliberately **not** on this base
    class, so a new subclass that forgets them raises ``AttributeError``
    instead of silently inheriting someone else's advice.
    """

    REFUSAL: int  # set on each subclass
    guidance: ClassVar[str]  # set on each subclass
    retryable: ClassVar[bool]  # set on each subclass

    def __init__(self, verb: int, retry_after_ms: int = 0, *, grant_id: int = 0) -> None:
        super().__init__(
            f"grant {grant_id}: use of verb {verb} refused: "
            f"{self.__class__.__name__} (code {self.REFUSAL}, "
            f"retry_after_ms {retry_after_ms})"
        )
        self.grant_id = grant_id
        self.verb = verb
        self.code = self.REFUSAL
        self.retry_after_ms = retry_after_ms


class NotGranted(GrantRefused):
    """The grant is not (or not yet) active, or the verb is outside its set."""

    REFUSAL = 0
    guidance = "You do not have this verb. Do not retry; petition for it or stop."
    retryable = False


class GrantExpired(GrantRefused):
    """The grant's expiry passed."""

    REFUSAL = 1
    guidance = "Your authority ran out. Petition again if the task still stands."
    retryable = False


class Revoked(GrantRefused):
    """Revoked by hold-Esc, panel, or policy."""

    REFUSAL = 2
    guidance = "A human revoked you. Stop. Do not petition again in this session."
    retryable = False


class RateLimited(GrantRefused):
    """The token bucket is empty; ``retry_after_ms`` hints the refill."""

    REFUSAL = 3
    guidance = "You are too fast. Wait retry_after_ms milliseconds, then retry."
    retryable = True


class Preempted(GrantRefused):
    """Physical human input owns the target right now."""

    REFUSAL = 4
    guidance = (
        "A human is working in the realm you are acting on. Yield, back off, "
        "do not race. This is per realm, not per session."
    )
    retryable = False


class ConsentHeld(GrantRefused):
    """The principal's own pending petition has a prompt up."""

    REFUSAL = 5
    guidance = (
        "A prompt of yours is up; a human is deciding. Wait, do not act. This "
        "means wait, not no: once your pending request is answered, retry."
    )
    retryable = True


class NoSurface(GrantRefused):
    """The realm has no surface (its shim crashed or exited)."""

    REFUSAL = 6
    guidance = "Nothing to act on yet. Cheap to retry."
    retryable = True


class OperationFailed(GrantRefused):
    """Server-side failure during this use (renderer, memfd, delivery).

    ``retryable`` is ``False`` even though ``guidance`` allows one retry: the
    single retry is a judgement for whoever reads the sentence, and a loop
    that reads only the flag would otherwise retry a broken core forever.
    """

    REFUSAL = 7
    guidance = (
        "The core failed on its own side. Not your fault, not a permission "
        "problem; retry once, then report rather than loop."
    )
    retryable = False


class AtCapacity(GrantRefused):
    """The deployment is at its realm capacity, so no new realm can start.

    Reachable only through ``realm_launch`` (wire version 2). A **policy**
    answer, not a server-side failure: nothing broke, the deployment
    declines — which is why it is not :class:`OperationFailed`.
    ``retry_after_ms`` is 0 because the core cannot know when a realm will
    exit, so this is not a rate limit in disguise and a caller that retries
    on a timer will spin.
    """

    REFUSAL = 8
    guidance = (
        "The deployment is at its realm capacity. Nothing broke, and this is "
        "not a rate limit: retry_after_ms is 0, so retrying on a timer spins. "
        "Wait until one of your realms exits, or report."
    )
    retryable = False


_REFUSAL_BY_CODE: dict[int, type[GrantRefused]] = {
    cls.REFUSAL: cls
    for cls in (
        NotGranted,
        GrantExpired,
        Revoked,
        RateLimited,
        Preempted,
        ConsentHeld,
        NoSurface,
        OperationFailed,
        AtCapacity,
    )
}


def refusal_error_by_code(
    verb: int, code: int, retry_after_ms: int, *, grant_id: int = 0
) -> GrantRefused:
    """Build the typed error for one ``refused`` event."""
    cls = _REFUSAL_BY_CODE.get(code)
    if cls is None:
        raise ServerContractViolation(f"server sent unknown refusal code {code}")
    return cls(verb, retry_after_ms, grant_id=grant_id)


# ---------------------------------------------------------------------------
# Exhaustiveness: one distinct class per wire value, no gaps, no overlaps.
# The enum value sets are restated here on purpose (not imported from
# protocol.py) so a drift between the two modules fails at import time.
# ---------------------------------------------------------------------------

assert sorted(_FATAL_BY_CODE) == list(range(10)), "fatal code mapping not exhaustive"
assert sorted(_RESOLUTION_BY_OUTCOME) == list(range(1, 7)), (
    "resolution outcome mapping not exhaustive"
)
assert sorted(_REFUSAL_BY_CODE) == list(range(9)), "refusal code mapping not exhaustive"
assert sorted({1, 4, *_ROWS_BY_REASON}) == list(range(1, 6)), "rows failure mapping not exhaustive"
