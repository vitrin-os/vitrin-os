# SPDX-License-Identifier: Apache-2.0
"""Protocol constants and enums, transcribed by hand from protocol/vitrin-v0.xml.

This module is deliberately *not* generated from the IDL: the Python SDK is
an independent second implementation of the wire format (decision D8), so
these values are written down by a human reading the XML and pinned by the
golden-vector tests. If the IDL and this file disagree, the IDL wins — fix
this file.
"""

from __future__ import annotations

import enum

# protocol/@version — the wire version integer offered in hello. The "v0"
# in the document family's name is the spec generation; the wire integer
# starts at 1 (the schema forbids 0) and is 2 today. Every version-1
# signature is byte-identical at version 2, so this SDK offering 2 changes
# nothing about the messages it already sends — it only widens what it can
# send and must decode.
#
# THIS COMMENT USED TO ENUMERATE VERSION 2 "in full", and the list was
# already false when P2.6.5 (issue #189) came to append to it: it named the
# launcher and the two layout facets and stopped there, while the wire had
# since gained the cross-realm clipboard, the pointer constraint, the idle
# inhibit, the seat's relative-motion and gesture events, and now the
# powerbox and the egress facet. A second closed list of the same facts is how
# one of them goes
# stale — the normative enumeration is `docs/protocol/00-conventions.md`
# §7.3, which is extended in the same edit as any `since=` addition, and it
# is deliberately not restated here. That this file and a parallel branch
# each rewrote the same paragraph, one restoring the list and one deleting
# it, is the argument for deleting it.
PROTOCOL_VERSION = 2

# --- object-id ranges (conventions section 3) ------------------------------

NULL_OBJECT_ID = 0
BOOTSTRAP_OBJECT_ID = 1  # vitrin_handshake on principal connections
CLIENT_ID_MIN = 2
CLIENT_ID_MAX = 0xFEFFFFFF  # [0xff000000, 0xffffffff] is server-reserved

# --- per-argument string bounds in bytes (conventions section 2.3) ---------

MAX_IDENTITY_BYTES = 2048
MAX_CREDENTIAL_TYPE_BYTES = 32
MAX_CREDENTIAL_BYTES = 32768
MAX_ERROR_MESSAGE_BYTES = 1024
MAX_REALM_NAME_BYTES = 64
MAX_RESOURCE_BYTES = 256
MAX_TEXT_BYTES = 4096
# vitrin_powerbox.designated.name — the basename of what the human designated,
# for display only. 255 bytes is the bound the IDL states for that argument:
# this dialect has no `max` attribute, it carries the bound as the
# machine-readable "(max N bytes)" token in the argument's own summary, which
# `protocol/vitrin-v0.rng` requires of every string argument by pattern. It is
# also the longest name a Linux filesystem holds, so the bound is the thing
# itself rather than a policy: a longer value on the wire is a server contract
# violation (`MessageDecoder.string` raises), not a name to truncate here.
MAX_DESIGNATION_NAME_BYTES = 255


class ErrorCode(enum.IntEnum):
    """vitrin_handshake.error — the ten connection-global fatal codes."""

    INVALID_OBJECT = 0
    INVALID_OPCODE = 1
    INVALID_ARGUMENT = 2
    OVERSIZED = 3
    FD_VIOLATION = 4
    PRE_HANDSHAKE = 5
    VERSION_UNSUPPORTED = 6
    AUTH_FAILED = 7
    INTERNAL = 8
    RESOURCE_EXHAUSTED = 9


class Verb(enum.IntFlag):
    """vitrin_grant.verb — the grantable verb bitfield.

    Every bit here is *defined on the wire*. Whether a given bit is **served**
    is a property of the deployment, not of the protocol: the IDL defines a
    verb ahead of anyone serving it, and a deployment that does not serve one
    refuses the petition "unsupported". That distinction is the whole reason
    the unserved bits are here. An out-of-range bit is fatal
    "invalid_argument" and kills the connection, so an SDK that omitted them
    would turn a recoverable refusal into a dead socket for any client that
    petitioned one. Read "unsupported" as "not here, not now", never as "not
    in this protocol".

    256 is the one bit left in that gap, and it must not be filled by
    guesswork: it is allocated repo-wide to a verb the IDL does not define
    yet, so it is still *out of range* and fatal. `realm_launch` took 512 for
    exactly that reason. 64 and 128 were in that gap until P2.6.5 landed
    `designate_file` and P2.7.2 landed `egress` on them, each from the same
    registry rather than from the next unused-looking power of two.
    """

    # vitrin-verb-set: all-verbs = observe, actuate_pointer, actuate_text, observe_cursor, layout_arrange, layout_focus, designate_file, egress, realm_launch
    OBSERVE = 1
    ACTUATE_POINTER = 2
    ACTUATE_TEXT = 4
    OBSERVE_CURSOR = 8  # refused "unsupported" by every deployment at version 2
    LAYOUT_ARRANGE = 16  # served by the reference core since WS-E.1.4
    LAYOUT_FOCUS = 32  # served by the reference core since WS-E.1.4
    DESIGNATE_FILE = 64  # served by the reference core since P2.6.6's picker landed
    EGRESS = 128  # served by the reference core since P2.7.3's egress proxy landed
    REALM_LAUNCH = 512  # resolves "unsupported" until a deployment serves it


# Every bit the IDL's verb enum defines. Petitioning a defined-but-unserved
# bit is legal and answered "unsupported"; a bit outside this mask is fatal.
VERB_MASK = int(
    Verb.OBSERVE
    | Verb.ACTUATE_POINTER
    | Verb.ACTUATE_TEXT
    | Verb.OBSERVE_CURSOR
    | Verb.LAYOUT_ARRANGE
    | Verb.LAYOUT_FOCUS
    | Verb.DESIGNATE_FILE
    | Verb.EGRESS
    | Verb.REALM_LAUNCH
)

# The verbs a deployment actually serves, as the IDL's own entry summaries
# state it: an entry carrying "refused unsupported in version 1" is unserved,
# and `tests/test_verb_parity.py` re-derives this constant from the IDL so the
# two cannot drift. Kept under its version-1 name because the *wire* did not
# change when the set widened — serving a verb is a deployment property, not a
# version property, and renaming this would imply otherwise.
#
# `layout_arrange` and `layout_focus` joined the set at WS-E.1.4: each gained a
# facet interface (`vitrin_layout_focus`, `vitrin_layout_arrange`), an
# enforcement arm and consent-prompt copy. Still out: `observe_cursor`
# (per-principal cursor delivery is M2's) and `realm_launch` — the latter for a
# reason that is about the VERSION rather than about any deployment, and that
# is why it stays out even though the reference core serves the verb since
# WS-E.1.1 (issue #207): a version-1 connection cannot mint `vitrin_launcher`
# at all (`get_launcher` is `since="2"`), so there is nothing for a version-1
# grant carrying the bit to be exercised through. The IDL says exactly that,
# and this constant is derived from the IDL's own summaries.
#
# `designate_file` (P2.6.5, issue #189) was out for BOTH reasons at once and is
# now out for the version one alone — which is why this constant did not move
# when the second reason went away. A version-1 connection cannot mint
# `vitrin_powerbox` (`get_powerbox` is `since="2"`), so a version-1 grant
# carrying the bit has nothing to be exercised through, exactly as
# `realm_launch` has not. The other half — "no deployment serves it at any
# version" — ended when P2.6.6 landed the core-drawn picker and
# `crates/vitrin-core/src/grants.rs` added the bit to `SERVED_VERB_BITS`; the
# reference core serves the verb at version 2 today, so a petition naming it is
# put to the human there instead of being resolved `unsupported` unasked --
# except in a session whose realms are not confined well enough to be held to the
# answer, `--isolation=off` among them (issue #350). Two
# things to keep straight about it: the considered consent copy for the verb
# landed at P2.6.8 (issue #192, D-048 — from P2.6.6 to P2.6.8 the card carried
# a minimum honest line, which is what let the verb be served at all), and
# whether any OTHER deployment serves it remains a deployment property no
# constant in this file can state.
#
# `egress` (128, P2.7.2 / issue #196) is out for the version reason alone too:
# `get_egress`, which mints its facet `vitrin_egress`, is `since="2"`. At
# version 2 the reference core has served it since P2.7.3 (issue #197), for a
# petition that names it alone over one `net:HOST:PORT` or, since P2.7.5, one
# `egress_template:NAME`, and any other deployment may decline it. This SDK can petition for it and has no codec for
# the facet (see `messages.py`).
# Those are refused "unsupported", and a petition mixing served and unserved
# verbs is refused whole — the core never silently narrows a verb set.
VERBS_SERVED_IN_VERSION_1 = int(
    Verb.OBSERVE
    | Verb.ACTUATE_POINTER
    | Verb.ACTUATE_TEXT
    | Verb.LAYOUT_ARRANGE
    | Verb.LAYOUT_FOCUS
)

# The SDK-level dotted names are these bits (per the IDL's verb enum text,
# which fixes the spelling: the first underscore of the wire name becomes a
# dot, so a second implementation has no name to invent). A wire name carrying
# no underscore has nothing to replace, so its dotted name is the wire name
# unchanged — `egress` is the first, and the IDL states that case rather than
# leaving it to be derived.
VERB_BY_DOTTED_NAME: dict[str, Verb] = {
    "observe": Verb.OBSERVE,
    "actuate.pointer": Verb.ACTUATE_POINTER,
    "actuate.text": Verb.ACTUATE_TEXT,
    "observe.cursor": Verb.OBSERVE_CURSOR,
    "layout.arrange": Verb.LAYOUT_ARRANGE,
    "layout.focus": Verb.LAYOUT_FOCUS,
    "designate.file": Verb.DESIGNATE_FILE,
    "egress": Verb.EGRESS,
    "realm.launch": Verb.REALM_LAUNCH,
}


class Persistence(enum.IntEnum):
    """vitrin_grant.persistence — the consent persistence ladder."""

    ONCE = 0
    WHILE_RUNNING = 1
    UNTIL_REVOKED = 2  # resolves "unsupported" in version 1
    ALWAYS = 3  # resolves "unsupported" in version 1


class Outcome(enum.IntEnum):
    """vitrin_grant.outcome — petition outcomes.

    ``LAYOUT_HELD`` arrived with wire version 2. It is here for exactly the
    reason ``Refusal.CAPACITY`` is: an outcome the SDK does not know decodes
    to ``ServerContractViolation``, which closes the connection — turning the
    recoverable admission answer the IDL's staging argument exists to
    guarantee into the connection death it exists to prevent.
    """

    GRANTED = 0
    DENIED = 1
    TIMED_OUT = 2
    UNAVAILABLE = 3
    UNSUPPORTED = 4
    BUSY = 5
    LAYOUT_HELD = 6


class Refusal(enum.IntEnum):
    """vitrin_grant.refusal — use-time refusal codes.

    ``CAPACITY`` arrived with wire version 2 and is reachable only through
    ``realm_launch``, which the reference core serves since WS-E.1.1. Whether
    any *particular* deployment serves it is still a deployment property, and
    every code the IDL defines is listed here regardless: a code the SDK does
    not know decodes to ``ServerContractViolation``, which is an accusation
    that the *server* broke the contract — the wrong answer for a refusal
    the IDL defines.
    """

    NOT_GRANTED = 0
    EXPIRED = 1
    REVOKED = 2
    RATE_LIMITED = 3
    PREEMPTED = 4
    CONSENT_HELD = 5
    NO_SURFACE = 6
    INTERNAL = 7
    CAPACITY = 8


class ConsentState(enum.IntEnum):
    """vitrin_consent.consent_state — prompt visibility states."""

    QUEUED = 0
    SHOWN = 1
    CLOSED = 2


class Format(enum.IntEnum):
    """vitrin_view.format — pixel formats (DRM fourcc values)."""

    XRGB8888 = 0x34325258  # 'XR24'
    ARGB8888 = 0x34325241  # 'AR24'


class FrameFlags(enum.IntFlag):
    """vitrin_view.frame_flags — reserved in version 1, always 0."""

    Y_INVERT = 1
    DMABUF = 2


# --- the semantic tree (vitrin_view, since version 2; P2.1.1 / P2.1.2) -----
#
# Transcribed from the IDL's `vitrin_view` enums like everything above, and
# pinned to it by `tests/test_semantic_parity.py` the way `Verb` is pinned by
# `tests/test_verb_parity.py`: a test that asserts the two agree, never a
# generator that makes one from the other (D8). The node vocabulary is
# AccessKit 0.25.2's (docs/protocol/12-semantic-nodes.md), but the VALUES are
# Vitrin's and never move, so a later pin only ever appends here.


class TreeFormat(enum.IntEnum):
    """vitrin_view.tree_format — the serialization a tree payload is in."""

    CANONICAL_V1 = 1


class TreeFlags(enum.IntFlag):
    """vitrin_view.tree_flags — how to read a ``tree_ready`` payload.

    Both bits are reserved for later epics (E2.2 deltas, E2.4 synthetic
    nodes) and no core sets either yet. This SDK reads full, app-reported
    trees only, so a set bit it did not ask for is a contract violation
    (:meth:`vitrin_os.client.Connection._verify_tree`).
    """

    DELTA = 1
    SYNTHETIC = 2


class ObserveOptions(enum.IntFlag):
    """vitrin_view.observe_options — what an observer asks of ``observe_tree``.

    ``ACCEPT_SYNTHETIC`` is a request flag, not a verb: it changes what the
    reply may contain, never what the grant authorizes. Reserved for E2.4;
    setting it today changes nothing on the wire's other side.
    """

    ACCEPT_SYNTHETIC = 1


OBSERVE_OPTIONS_MASK = int(ObserveOptions.ACCEPT_SYNTHETIC)
TREE_FLAGS_MASK = int(TreeFlags.DELTA | TreeFlags.SYNTHETIC)


class RowsFailure(enum.IntEnum):
    """vitrin_view.rows_failure — why an ADMITTED ``request_rows`` brought no
    rows. Never an authority answer: those are ``vitrin_grant.refused``."""

    #: The app does not hand over the rows of this node, or of any.
    NOT_OFFERED = 1
    #: It did not answer in time, or still owes an answer that ran out.
    TIMED_OUT = 2
    #: Too many are unanswered, on this connection or on this view.
    BUSY = 3
    #: The node is not in the view's tree, or left it meanwhile.
    GONE = 4
    INTERNAL = 5


class NodeRole(enum.IntEnum):
    """vitrin_view.node_role — AccessKit 0.25.2's ``Role``, one to one.

    182 entries in AccessKit's declaration order, ``snake_case`` names
    upper-cased here (``PasswordInput`` is ``password_input`` on the page and
    ``PASSWORD_INPUT`` here). Matching by role is matching by these values,
    so ``TEXT_INPUT`` does not find a ``PASSWORD_INPUT``: the distinction is
    one an agent's policy may need, and it is kept on purpose.
    """

    UNKNOWN = 0
    TEXT_RUN = 1
    CELL = 2
    LABEL = 3
    IMAGE = 4
    LINK = 5
    ROW = 6
    LIST_ITEM = 7
    LIST_MARKER = 8
    TREE_ITEM = 9
    LIST_BOX_OPTION = 10
    MENU_ITEM = 11
    MENU_LIST_OPTION = 12
    PARAGRAPH = 13
    GENERIC_CONTAINER = 14
    CHECK_BOX = 15
    RADIO_BUTTON = 16
    TEXT_INPUT = 17
    BUTTON = 18
    DEFAULT_BUTTON = 19
    PANE = 20
    ROW_HEADER = 21
    COLUMN_HEADER = 22
    ROW_GROUP = 23
    LIST = 24
    TABLE = 25
    LAYOUT_TABLE_CELL = 26
    LAYOUT_TABLE_ROW = 27
    LAYOUT_TABLE = 28
    SWITCH = 29
    MENU = 30
    MULTILINE_TEXT_INPUT = 31
    SEARCH_INPUT = 32
    DATE_INPUT = 33
    DATE_TIME_INPUT = 34
    WEEK_INPUT = 35
    MONTH_INPUT = 36
    TIME_INPUT = 37
    EMAIL_INPUT = 38
    NUMBER_INPUT = 39
    PASSWORD_INPUT = 40
    PHONE_NUMBER_INPUT = 41
    URL_INPUT = 42
    ABBR = 43
    ALERT = 44
    ALERT_DIALOG = 45
    APPLICATION = 46
    ARTICLE = 47
    AUDIO = 48
    BANNER = 49
    BLOCKQUOTE = 50
    CANVAS = 51
    CAPTION = 52
    CARET = 53
    CODE = 54
    COLOR_WELL = 55
    COMBO_BOX = 56
    EDITABLE_COMBO_BOX = 57
    COMPLEMENTARY = 58
    COMMENT = 59
    CONTENT_DELETION = 60
    CONTENT_INSERTION = 61
    CONTENT_INFO = 62
    DEFINITION = 63
    DESCRIPTION_LIST = 64
    DETAILS = 65
    DIALOG = 66
    DISCLOSURE_TRIANGLE = 67
    DOCUMENT = 68
    EMBEDDED_OBJECT = 69
    EMPHASIS = 70
    FEED = 71
    FIGURE_CAPTION = 72
    FIGURE = 73
    FOOTER = 74
    FORM = 75
    GRID = 76
    GRID_CELL = 77
    GROUP = 78
    HEADER = 79
    HEADING = 80
    IFRAME = 81
    IFRAME_PRESENTATIONAL = 82
    IME_CANDIDATE = 83
    KEYBOARD = 84
    LEGEND = 85
    LINE_BREAK = 86
    LIST_BOX = 87
    LOG = 88
    MAIN = 89
    MARK = 90
    MARQUEE = 91
    MATH = 92
    MENU_BAR = 93
    MENU_ITEM_CHECK_BOX = 94
    MENU_ITEM_RADIO = 95
    MENU_LIST_POPUP = 96
    METER = 97
    NAVIGATION = 98
    NOTE = 99
    PLUGIN_OBJECT = 100
    PROGRESS_INDICATOR = 101
    RADIO_GROUP = 102
    REGION = 103
    ROOT_WEB_AREA = 104
    RUBY = 105
    RUBY_ANNOTATION = 106
    SCROLL_BAR = 107
    SCROLL_VIEW = 108
    SEARCH = 109
    SECTION = 110
    SECTION_FOOTER = 111
    SECTION_HEADER = 112
    SLIDER = 113
    SPIN_BUTTON = 114
    SPLITTER = 115
    STATUS = 116
    STRONG = 117
    SUGGESTION = 118
    SVG_ROOT = 119
    TAB = 120
    TAB_LIST = 121
    TAB_PANEL = 122
    TERM = 123
    TIME = 124
    TIMER = 125
    TITLE_BAR = 126
    TOOLBAR = 127
    TOOLTIP = 128
    TREE = 129
    TREE_GRID = 130
    VIDEO = 131
    WEB_VIEW = 132
    WINDOW = 133
    PDF_ACTIONABLE_HIGHLIGHT = 134
    PDF_ROOT = 135
    GRAPHICS_DOCUMENT = 136
    GRAPHICS_OBJECT = 137
    GRAPHICS_SYMBOL = 138
    DOC_ABSTRACT = 139
    DOC_ACKNOWLEDGEMENTS = 140
    DOC_AFTERWORD = 141
    DOC_APPENDIX = 142
    DOC_BACK_LINK = 143
    DOC_BIBLIO_ENTRY = 144
    DOC_BIBLIOGRAPHY = 145
    DOC_BIBLIO_REF = 146
    DOC_CHAPTER = 147
    DOC_COLOPHON = 148
    DOC_CONCLUSION = 149
    DOC_COVER = 150
    DOC_CREDIT = 151
    DOC_CREDITS = 152
    DOC_DEDICATION = 153
    DOC_ENDNOTE = 154
    DOC_ENDNOTES = 155
    DOC_EPIGRAPH = 156
    DOC_EPILOGUE = 157
    DOC_ERRATA = 158
    DOC_EXAMPLE = 159
    DOC_FOOTNOTE = 160
    DOC_FOREWORD = 161
    DOC_GLOSSARY = 162
    DOC_GLOSS_REF = 163
    DOC_INDEX = 164
    DOC_INTRODUCTION = 165
    DOC_NOTE_REF = 166
    DOC_NOTICE = 167
    DOC_PAGE_BREAK = 168
    DOC_PAGE_FOOTER = 169
    DOC_PAGE_HEADER = 170
    DOC_PAGE_LIST = 171
    DOC_PART = 172
    DOC_PREFACE = 173
    DOC_PROLOGUE = 174
    DOC_PULLQUOTE = 175
    DOC_QNA = 176
    DOC_SUBTITLE = 177
    DOC_TIP = 178
    DOC_TOC = 179
    LIST_GRID = 180
    TERMINAL = 181


class NodeState(enum.IntEnum):
    """vitrin_view.node_state — one member of a node's state set.

    Identifiers, not bit positions: the set is sparse (the Vitrin extension
    namespace starts at ``0x8000``), so a node carries a list of these and
    this SDK models it as a ``frozenset``. A state absent from the set is
    false. Implied states are the producer's to emit (``CHECKED`` implies
    ``CHECKABLE``, ``EXPANDED`` implies ``EXPANDABLE``, ``SELECTED`` implies
    ``SELECTABLE``), so a lookup by ``CHECKABLE`` finds every toggle.
    """

    FOCUSED = 0
    DISABLED = 1
    READ_ONLY = 2
    REQUIRED = 3
    HIDDEN = 4
    MODAL = 5
    BUSY = 6
    VISITED = 7
    MULTISELECTABLE = 8
    CHECKABLE = 9
    CHECKED = 10
    MIXED = 11
    EXPANDABLE = 12
    EXPANDED = 13
    SELECTABLE = 14
    SELECTED = 15
    INVALID = 16
    INVALID_GRAMMAR = 17
    INVALID_SPELLING = 18
    #: Reserved for E2.3: the node is mid-transition and its geometry is not
    #: final.
    IN_TRANSITION = 0x8000
    #: Reserved for E2.4: the node was inferred from pixels, not reported by
    #: the app. An agent sees one only if it asked with ``accept_synthetic``.
    SYNTHETIC = 0x8001


class NodeProperty(enum.IntEnum):
    """vitrin_view.node_property — the ids a node record's properties carry.

    A reader skips an id it does not know, which is how the set grows inside
    ``canonical_v1``; this SDK decodes every one of these but ``SOURCE_KEY``.
    """

    NAME = 1
    DESCRIPTION = 2
    VALUE = 3
    #: How many rows a list has and which of them a row is, by the app's own
    #: word (P2.1.12); see ``Node.rows``.
    POSITION_IN_SET = 4
    SIZE_OF_SET = 5
    ROW_COUNT = 6
    CONFIDENCE = 0x8000
    #: The shim's opaque name for a node's source (P2.2.1), there for the
    #: core's node identity. An observer skips it and never uses it as an id.
    SOURCE_KEY = 0x8001
    #: How many of a node's children the producer left out of the tree.
    CHILDREN_OMITTED = 0x8002


# The canonical_v1 bounds (docs/protocol/12-semantic-nodes.md, "Bounds that
# hold the core's memory, not just a reader's"). A payload over any of them is
# malformed and rejected whole.
TREE_MAGIC = b"VTRE"
MAX_TREE_BYTES = 16 * 1024 * 1024
MAX_TREE_NODES = 65536
MAX_NODE_STATES = 64
MAX_NODE_PROPERTIES = 64
#: Over the whole tree, unknown ids included.
MAX_TREE_PROPERTIES = 8 * MAX_TREE_NODES
MAX_NODE_STRING_BYTES = 4096

# vitrin_view.request_rows: how many rows one request may ask for, what the
# last place asked for may not pass, and where the ids of rows that are not
# drawn begin (no node of a view's tree has one from there on).
MAX_ROWS_PER_REQUEST = 4096
MAX_ROW_END = 0xFFFFFFFF
UNDRAWN_ID_MIN = 0x80000000


class ButtonState(enum.IntEnum):
    """vitrin_actuator_pointer.button_state."""

    RELEASED = 0
    PRESSED = 1


class Axis(enum.IntEnum):
    """vitrin_actuator_pointer.axis."""

    VERTICAL = 0
    HORIZONTAL = 1


class LayoutMode(enum.IntEnum):
    """vitrin_layout_arrange.mode — the two arrangements the scene can express.

    A closed pair rather than a boolean, so a scene able to express a third
    arrangement appends an entry here instead of needing a second request.
    An out-of-range value is fatal ``invalid_argument`` server-side, which is
    why :func:`vitrin_os.messages.encode_set_fullscreen` refuses one locally.
    """

    WINDOWED = 0
    FULLSCREEN = 1


# The powerbox's three enums (`vitrin_powerbox.mode`, `.kind`, `.refusal`).
# The IDL spells them `mode`, `kind` and `refusal`; this module is flat, and two
# of those three names are already taken by other interfaces' enums
# (`vitrin_layout_arrange.mode` is `LayoutMode`, `vitrin_grant.refusal` is
# `Refusal`), so each is prefixed with what it belongs to. `Refusal` and
# `PowerboxRefusal` are NOT two spellings of one thing: they are the two
# different voices the IDL is at pains to keep apart — `Refusal` answers
# whether the grant may ask at all, and comes from the enforcement chokepoint;
# `PowerboxRefusal` answers what happened after an ask was allowed, and comes
# from the human or from the core's own refusal to designate what they chose.


class DesignationMode(enum.IntEnum):
    """vitrin_powerbox.mode — the access a designation carries.

    On ``request_file`` it is what the ask is *for* and what chrome the picker
    opens with (an open dialog, or one that also offers to create). On
    ``designated`` it is the **effective** access the human approved, which may
    be narrower: a ``READ_WRITE`` ask answered ``READ`` is an approval, not a
    refusal. There is deliberately no write-only rung — the pair exists to be
    put to a human in one sentence.
    """

    READ = 0
    READ_WRITE = 1


class DesignationKind(enum.IntEnum):
    """vitrin_powerbox.kind — what a designated descriptor names.

    Redundant with which request was answered (terminals pair in request
    order), and carried anyway so a receiver that logs or hands the descriptor
    onward need not reconstruct it from a request it may no longer have.
    """

    FILE = 0
    DIRECTORY = 1


class PowerboxRefusal(enum.IntEnum):
    """vitrin_powerbox.refusal — why an ADMITTED ask produced no descriptor.

    Never an authority verdict: every code here is compatible with a perfectly
    live grant, and an authority answer arrives as ``vitrin_grant.refused``
    instead. The set is deliberately small and says nothing about the
    filesystem — no code distinguishes "you chose a file you may not open" from
    "you cancelled", because that would let an agent probe the human's
    filesystem one prompt at a time.
    """

    CANCELLED = 0
    TIMED_OUT = 1
    #: No card could be raised: this principal already has one up, or the
    #: deployment's designation ledger is full. The two are deliberately not
    #: distinguished; the retry advice is identical.
    BUSY = 2
    #: The human chose and the core would not designate it — the entry could
    #: not be resolved without following a symlink, or it lost the race between
    #: the confirmation and the open. It says nothing about whether the entry
    #: exists.
    UNRESOLVABLE = 3


# Linux evdev button codes for convenience (the wire carries the raw code).
BTN_LEFT = 0x110
BTN_RIGHT = 0x111
BTN_MIDDLE = 0x112

# memfd seal bits (linux/fcntl.h) — the frame_ready memfd contract requires
# all four. Python's fcntl module exposes F_SEAL_* on Linux, but the values
# are restated here so the contract check cannot silently weaken on a build
# whose fcntl lacks a constant.
F_SEAL_SEAL = 0x0001
F_SEAL_SHRINK = 0x0002
F_SEAL_GROW = 0x0004
F_SEAL_WRITE = 0x0008
REQUIRED_FRAME_SEALS = F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE
# vitrin_view.tree_ready's memfd is "sealed against shrinking, growing and
# writing exactly as frame_ready's memfd is". Those three are the seals that
# make the bytes immutable, and they are what this SDK requires; F_SEAL_SEAL
# only stops a fourth seal being added, which no reader depends on.
REQUIRED_TREE_SEALS = F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE
