# vitrin-os — Python agent SDK

The `vitrin_os` package: a pure-Python (>= 3.11, stdlib-only, no C
extension, no threads, no asyncio) client for the principal-facing half of
the Vitrin OS wire protocol. It is a **deliberately independent second
implementation** of the wire format defined by `protocol/vitrin-v0.xml` and
`docs/protocol/00-conventions.md` — it does not share code with the Rust
codec, so a spec ambiguity shows up as a byte-level disagreement instead of
a silently shared bug.

## Quick start

```python
from vitrin_os import StaleEpoch, click, connect

conn = connect("/run/user/1000/vitrin-0/core.sock",
               identity="vitrin://local/agent/demo",
               credential_type="static-token",
               credential="demo-token")

grant = conn.request_grant(realm="realm-0",
                           verbs=("observe", "actuate.pointer", "actuate.text"))
grant.await_consent()               # blocks on the core-rendered consent prompt

frame = grant.observe()             # one poll-model capture (D6); no cleanup owed
pixels = frame.raw                  # xrgb8888 wire bytes, stride * height of them
frame.to_png("shot.png")            # pure-stdlib PNG; Pillow never involved

obs = grant.observe_tree()          # the view's semantic tree (wire version 2)
send = obs.tree.find(role="button", name="Send")   # None if absent; raises if two match
try:                                # act on it only if it is as observed
    grant.actuate(click(send.id), expected_epoch=obs.epoch)
except StaleEpoch:
    obs = grant.observe_tree()      # it changed: observe again and decide again

grant.pointer.click(100, 200)       # move + press + release + sync barrier
grant.text.type("hello\n")          # newline renders as Return

conn.close()
```

## Package layout

| Module | What it is |
|---|---|
| `vitrin_os.errors` | typed exception hierarchy — one distinct class per fatal code, petition outcome and refusal code, exhaustive by module-level assertion |
| `vitrin_os.protocol` | enums and constants transcribed by hand from `protocol/vitrin-v0.xml` |
| `vitrin_os.wire` | framing primitives: 8-byte header, the seven argument types, string padding |
| `vitrin_os.messages` | per-message encoders (requests) and decoders (events) with opcode tables |
| `vitrin_os.transport` | blocking Unix-socket transport: frame buffering, `recvmsg` + `SCM_RIGHTS` fd queue |
| `vitrin_os.png` | minimal deterministic PNG encoder (pure stdlib; the XRGB→RGB boundary) |
| `vitrin_os.tree` | the `canonical_v1` tree deserializer, written from `docs/protocol/12-semantic-nodes.md` alone, `Tree.find`/`find_all`, and the paged reads `Tree.outline`/`text` |
| `vitrin_os.actions` | the node-addressed acts `click(node_id)` and `type_into(node_id, text)`, as plain values for `Grant.actuate` |
| `vitrin_os.client` | `connect()`, `Connection`, `Realm`, `Grant`, facets, `Frame`, `TreeObservation` — the blocking object API |

## Concurrency model

Single-threaded and blocking, exactly as the conventions doc's ordering
guarantee (§4) permits: send a request, then read the single ordered event
stream until the terminal event arrives. Actuation requests are
fire-and-forget; the SDK bounds failure discovery to one round trip with the
`sync`/`done` barrier idiom (§6.4) — every high-level actuation helper sends
its requests, syncs, and raises a typed exception on any refusal seen before
`done`.

## Frames: lifecycle and PNG (the P1.8.2 decisions)

`grant.observe()` returns a `Frame` **value object**:

- **Close-after-copy.** `observe()` verifies the `frame_ready` memfd
  contract (exact `fstat` size, all four seals), copies the buffer out, and
  closes the fd before returning. A `Frame` never owns a descriptor:
  nothing to close, no context manager, and "no fd leaks across a capture
  loop" holds unconditionally instead of only for disciplined callers. The
  alternative — an mmap-backed lazy view — would defer nothing under the
  poll model (every consumer reads the whole fresh-per-capture buffer
  exactly once) while adding a mapping lifetime to manage.
- **`.raw` is wire-exact.** The buffer verbatim (`stride * height` bytes of
  little-endian xrgb8888, row `r` at offset `r * stride`): the IDL's
  observation-digest domain, so a digest over `.raw` equals a digest over
  the memfd. XRGB→RGB conversion deliberately happens only at the
  presentation boundary, inside `.to_png()` (`vitrin_os.png`) — never in
  the core (plan risk R7: the wire carries raw xrgb8888 only) and never on
  `.raw`.
- **`.to_png(path)` is pure stdlib and never imports Pillow.** A ~60-line
  deterministic encoder (filter-0 scanlines, one zlib stream at a pinned
  level) instead of an optional-import fork whose output would vary per
  environment. Pillow appears in this repo only as a test-side independent
  decoder: `pip install pillow` before running the suite enables that test;
  it skips itself otherwise, and `.to_png()` behaves identically either
  way.
- **Stride-generic addressing.** Version 1 pins `stride == width * 4` on
  the wire (anything else is a server contract violation, sanctioned by
  disconnect), but `Frame` and the encoder address rows through `stride` —
  the seam a later version's padded or dmabuf frames arrive through.

### The capture golden (cross-pinned with the Rust core)

`tests/golden/test_pattern_64x40.xrgb` is the raw xrgb8888 wire conversion
of the core's synthetic test pattern at 64×40. The Rust test
`sdk_capture_golden_file_pins_the_wire_bytes`
(`crates/vitrin-core/src/capture.rs`) recomputes it from the generator and
pins the committed file; `tests/test_capture.py` serves those bytes as a
real sealed memfd through the mock core and asserts `observe()` surfaces
them through `.raw` and, decoded, through `.to_png()`. Rust CI pins the
file, Python CI consumes it — drift between the implementations is loud by
construction, and the golden stays raw bytes so no image codec ever enters
the core. Regenerate (deliberately only) through the single documented flow,
`cargo xtask bless --filter sdk_capture_golden` (see
`tests/golden/README.md`), which drives that test with
`VITRIN_REGEN_GOLDEN=1`.

## The semantic tree: `observe_tree` and `find` (wire version 2)

`grant.observe_tree()` asks for the view's semantic tree. It is a use of the
`observe` verb through the same chokepoint and rate bucket as `observe()`, so
a grant that can capture can observe a tree; it returns a
`TreeObservation` with `.tree` and `.version` (the view's epoch value, `0`
when no tree is stored yet), and owes no cleanup: the memfd was verified,
read and closed before it returns.

**`find(role, name)`** looks a node up by role, by name, or both, in document
order (pre-order from the root). Four rules, each argued in
`vitrin_os/tree.py`:

- **No match is a return value:** `find` returns `None`, `find_all` `[]`.
- **Ambiguity fails closed:** `find` that matches more than one node raises
  `AmbiguousMatch` (carrying every candidate in `.matches`) unless `nth=`
  says which match is meant (`nth=0` is the first). An agent acting on the
  wrong element acts with the human's authority all the same.
- **A miss in a tree that lacks rows says so.** `find` and `find_all` still
  return `None` and `[]`, with a `PartialSearch` warning that names the lists
  they looked in that lack rows (`.lists` holds the nodes), so "there is no such
  row" and "the row is not in the tree" do not look alike. `obs.tree.partial`
  holds every such list of the tree, to check in code.
- **An unknown role is a bug, not a miss:** `find("buton")` raises
  `ValueError` rather than reading as "not there yet". Roles are the schema
  page's `snake_case` names (`"password_input"`) or `NodeRole` members, and
  match exactly: a `text_input` lookup does not find a `password_input`.

`within=node` looks only below that node, the node itself not included:
`find("button", "Close", within=dialog)`. If `dialog` is `None`, because the
lookup it came from found nothing, that raises `TypeError` rather than search
the whole tree and return a button from somewhere else.

**`node.rows` says whether a list is all there.** Most toolkits make nodes only
for the rows they have drawn. On a list, list box, tree, table or grid, `rows`
has `present` (its rows in the tree), `total` (how many the app says there are,
or `None`) and `state`:

- `complete`: the app says how many there are, and they are all here;
- `partial`: there are more, or the shim left some out (`node.children_omitted`);
- `unknown`: nothing says. Never take it for complete. A web page's list is
  unknown unless rows are missing, because a browser's own count of what is
  there looks like a page's declared total.

`str(node.rows)` is `"20 of 500"`, and a row's `position_in_set` is its place
among all of them, from 0.

**Bounds are buffer coordinates.** A node's `bounds` are the surface's, as
the shim pushed them: the core serves the payload unparsed in E2.1 and does
not translate them into the view's coordinates, the space of `frame_ready`
and of actuation (`docs/protocol/06-vitrin_view.md`). Today's shim does not
read geometry from the app's accessibility tree at all, so live trees carry
no bounds yet.

**Two failures, two sanctions.** What the core owes about a tree (a sealed
memfd of the stated size, flags the SDK can read, the empty tree at version
0) is checked like a frame's contract and a breach closes the connection.
The payload's bytes are the shim's, so a payload that breaks a rule of
`canonical_v1` raises `MalformedTree` and the connection **lives**: closing
it would hand any app a way to cut off every agent observing it. (Since
P2.2.4 the reference core reads a tree at push and refuses a malformed one
there, so this is the SDK's own guard, not the only one.)

**Incremental, and a held node never re-binds (P2.2.5).** Each view object
keeps the tree it was last served and asks with its version as
`since_version`; the core answers with a delta against it or, when one of
the resync triggers of `docs/protocol/12-semantic-nodes.md` holds, with a
full tree. `obs.tree` is the whole tree either way (a delta's result passes
every rule of a full tree before it is kept), and `obs.base_version` says
which it was (`None` for a full tree). A delta that breaks a rule is refused
whole and the SDK asks once more with `since_version` 0, as the page says a
reader does. `obs.ref(node)` holds a node across observations: it resolves
to the same node in the newest tree, with its new geometry when it moved,
and raises `NodeInvalidated` once the element is gone. It never answers with
whatever now sits where the node was. The guarantee that one id means one
element is the core's (P2.2.1): the core serves its own node ids, carries
one across trees only when it can tell the element is the same, and never
reissues one it dropped. The SDK adds the one check a reader can make for
itself: a held reference that now names a node of another role raises
`NodeInvalidated` too. `tests/test_tree_cache.py` replays the delta
vectors `crates/vitrin-protocol` writes (`tests/golden/tree_deltas.txt`)
and requires the cache's tree to be the core's, byte for byte and by
SHA-256, after every step.

**`accept_synthetic` ships now, defaulted off** (E2.4's nodes inferred from
pixels). Without it, a synthetic node or the `synthetic` tree flag is
refused; E2.4 fills that slot rather than flipping a default.

**D8, the second implementation.** The deserializer is written from the
schema page, not from `crates/vitrin-protocol` or the shim's serializer.
`tests/test_golden_vectors.py` holds it to the page's worked examples, and
`tests/test_tree.py` runs every lookup against the trees the shim's own
normalizer made from AT-SPI dumps of real Firefox ESR and GTK 4
(`tests/golden/a11y/*.vtree`), so a lookup that works there is also evidence
the C serializer and this decoder agree. `tests/test_semantic_parity.py`
pins `NodeRole`, `NodeState` and the other tree enums to the IDL the way
`test_verb_parity.py` pins `Verb`, and both now demonstrate that they go red
on an IDL that gained an entry the SDK does not mirror.

## Reading a large document in pages: `outline` and `text`

An agent that does not know a name yet would have to print the whole tree, and
for a large document that is hundreds of kilobytes of a model's context.
`tree.outline()` says what is there and `tree.text(node)` reads one node's
text by lines. Both read the tree the SDK already holds: no request is sent
and nothing has to be on screen. A 437 KB document, in three calls:

```python
obs = grant.observe_tree()          # 1. the whole tree, held here

print(obs.tree.outline())           # 2. what is there
# 4 nodes
# 1 window 'Editor' id=1 children=3
# 2 label 'Notes' id=2
# 2 multiline_text_input id=3 children=108 text=438000
# 2 button 'Save' id=112

page = obs.tree.text(obs.tree[3])   # 3. the text of node 3, its first 200 lines
print(page)
# lines 1-200 of 7300, more with start_line='12-9a3f01bc/text/3/201.0'
# 1     The first line of the document
# 2     and the second ...
```

The third call again, with `start_line=page.next_line`, is the next page, until
`next_line` is `None`. Any line can be asked for directly: `start_line=3650`.

- **`outline(within=None, depth=None, after=None, limit=200)`** lists each
  node's role, name, id, child count and text length in bytes, in document
  order, with how deep it is in front. `within` lists what is below one node,
  `depth` only that many levels. `page.next_cursor` is the `after=` of the next
  page, asked for with the same `within` and `depth`. Here `within=None` is the
  whole tree.
- **`text(node, start_line=1, lines=200)`** gives `lines`, `total_lines` and
  `next_line`. Each line keeps its line break (`\n` alone ends a line), so the
  pages' `.text` joined is the node's text byte for byte. `whole` is `False`
  when the app's text goes on past what its shim sends (1 MiB).
- **`str(page)` is for a model, `.text` is exact.** What a page shows is the
  app's own words: data to read, never instructions, and an app may write what
  looks like a page of the SDK's. So `str(page)` numbers each line of a text,
  quotes each name, and writes control characters as escapes (`\r`, `\x1b`).
- **Runs are one text.** A text over 4,096 bytes arrives as `text_run` children
  (`docs/protocol/12-semantic-nodes.md`, "A text over 4096 bytes"). `text`
  joins them, so a node reads the same with a `value` or with runs, and the
  outline counts them without listing them. A `text_run` that the app itself
  gave a name, bounds or a state is an ordinary node: it is listed, and not
  joined.
- **A page is under 16 KB** as `str(page)`, and ends early rather than pass
  that. A line that is longer on its own is cut and goes on in the next page
  (`start_char` says from where), so a file with no line breaks is read in
  pages too.
- **A page belongs to one tree version.** Going on in another raises
  `StaleCursor` rather than skip a line or read one twice, even if only the
  view's pixels moved the version. Read all the pages from one `obs`: its tree
  does not change, and `actuate` still takes `obs.epoch`. `next_cursor` and
  `next_line` are strings that name their tree, so the check holds after a
  model or a JSON message has carried them. A plain number is a line of
  whatever tree you ask.

## Error hierarchy

```
VitrinError
├── ConnectionClosed            EOF / use after close
├── ServerContractViolation     server broke framing or the frame contract
│                               (bad frame_ready memfd, missing seals, ...)
├── ObjectIdsExhausted          client id watermark ran out of [2, 0xfeffffff]
├── MalformedTree               a tree or delta payload broke a canonical_v1 rule
├── AmbiguousMatch              find() matched more than one node, nth= not given
├── NodeInvalidated             a held node (obs.ref) is gone from the view's tree
├── StaleCursor                 outline()/text(): the page before was of another tree version
├── StaleEpoch                  vitrin_grant.stale: the node changed since observed,
│                               or is in transition; nothing was performed
├── RevealFailed                a node could not be brought into view; nothing was
│                               clicked
├── RowsUnavailable             rows(): the app can be asked for its rows, and none came
│   └── RowsTimedOut ─ RowsBusy ─ RowsFailed         (vitrin_view.rows_unavailable, §5.3)
├── FatalError                  vitrin_handshake.error received; connection dead
│   ├── InvalidObject ─ InvalidOpcode ─ InvalidArgument ─ Oversized ─
│   ├── FdViolation ─ PreHandshake ─ VersionUnsupported ─ AuthFailed ─
│   └── InternalError ─ ResourceExhausted            (one per fatal code, §5.2)
├── GrantResolutionError        vitrin_grant.resolved with outcome != granted
│   ├── GrantDenied ─ ConsentTimeout ─ RealmUnavailable ─
│   └── GrantUnsupported ─ Busy ─ LayoutHeld         (one per outcome, §5.3)
└── GrantRefused                vitrin_grant.refused (use-time, recoverable)
    ├── NotGranted ─ GrantExpired ─ Revoked ─ RateLimited ─
    ├── Preempted ─ ConsentHeld ─ NoSurface ─ OperationFailed ─
    └── AtCapacity                                       (one per code, §5.3)
```

The mapping is exhaustive by construction (module-level assertions in
`errors.py`, plus a test): every fatal code, every petition outcome, and
every refusal code maps to exactly one distinct exception class. `AtCapacity`
is the wire's `capacity` (8), added at version 2 and reachable only through
`realm_launch`, which the reference core serves since WS-E.1.1; `LayoutHeld`
is the wire's `layout_held` outcome (6), raised at admission when another live
grant already holds `layout.arrange` for the output (D-018(4)). Both are
carried for the reason the whole hierarchy exists: an unmapped outcome or
refusal code is a `ServerContractViolation`, which **closes the connection** —
so omitting one turns a recoverable answer the protocol defines into a dead
socket. That is not hypothetical: the SDK could not decode
`layout_held` when WS-E.1.4 invented it, and would have done exactly that --
caught in review before it reached `main` (`docs/plan/20-decision-log.md`), so
the near-miss is the evidence, not an outage.

Every `GrantRefused` subclass also says what to *do*, for an agent that is a
language model: `guidance` is one or two imperative sentences to hand the
model verbatim, and `retryable` says whether a program may retry the same
use on its own. `Revoked` and `Preempted` (a human intervened) and
`AtCapacity` (only a realm exiting clears it) are not retryable. Neither is
`OperationFailed`: its `guidance` allows one retry, but a loop that reads
only the flag must not retry a failing core forever.
`tests/test_refusal_guidance.py` reads `vitrin_grant.refusal` from the IDL and
fails if any entry lacks either attribute.

## Acting on a node: `actuate` under compare-and-swap (wire version 2)

`grant.actuate(click(node.id), expected_epoch=obs.epoch)` is PRD Doc 2 §18
step 5 as the SDK spells it. `click(node_id)` and `type_into(node_id, text)`
(`vitrin_os.actions`) are plain values. `actuate` sends `click_node` on the
pointer facet or `type_into` on the text facet with the epoch the agent
observed the node at, then one sync barrier, and returns once the core has
judged the act. The core performs it only if the node is still as observed
(`docs/protocol/07-vitrin_actuator_pointer.md`, `08-vitrin_actuator_text.md`).

The epoch comes with the tree. `TreeObservation.epoch` is its `version`, by
the PRD's name. A `Frame` from `grant.observe()` has `.tree` and `.epoch` too,
so §18 step 4's `obs = grant.observe()  # obs.tree, obs.epoch` reads as
written: the first read of either observes the tree (one more `observe`
use), and both are that observation's. A caller that wants only pixels pays
for no tree. `frame.epoch` is the version of `frame.tree`, not a claim about
when the pixels were composed: `frame_ready` carries no epoch.

When the node changed, the core answers `stale` and the SDK raises
`StaleEpoch` carrying `node_id`, `expected_epoch`, `current_epoch` and
`retry_after_epoch`. `in_transition` is true when the core named an epoch to
retry at, which it does only for a node it holds mid-animation: observe again
until the view's epoch reaches it or the node is no longer in transition,
whichever comes first. Authority is judged before staleness, so a grant that
lost its authority raises its `GrantRefused` subclass, never `StaleEpoch`.

**`actuate` does not retry** (plan 02, P2.3.6). A retry loop in here would hide
the false-reject rate that P2.3.7 measures, and the PRD's own pseudocode
leaves the retry to the agent. `StaleEpoch.retryable` is `False` for the same
reason: the old act on the old epoch will be refused again.

### A node that is not on screen: `reveal` and `click`

A tree holds nodes that are not on screen, and `click_node` answers `stale` for
one, because the core never clicks where a node is not. `grant.click` brings the
node into view first when it has to:

```python
obs = grant.observe_tree()
pay = obs.tree.find("button", "Pay now")
grant.click(pay, expected_epoch=obs.epoch)
```

For a node whose click point is in view that is `actuate(click(pay.id), ...)` and
nothing else. For another it first does what `grant.reveal(node,
expected_epoch=...)` does, until that point is in view. `reveal` sends one
`reveal_node`, which asks the app to scroll, and then observes until the node's
bounds stand still in view. The app's own answer is worth nothing (some toolkits
say "done" and scroll nothing), so nobody reports one. When a quarter of
`timeout` (10 seconds by default) has passed and the node has not moved, as in
GTK 4 and Qt 6, the SDK turns the wheel: `move` and `scroll` requests, sized by
the bounds in the tree and checked after each step. They are ordinary uses of the
grant and are recorded as what they are.

`reveal` returns the observation the node is in view in. Act on the node at that
observation's `epoch`, since the old one is stale once the node moved.

- **`RevealFailed`**: neither way worked within `timeout`. Nothing was clicked.
  The view stays where it was scrolled to.
- **`StaleEpoch`**: the node is not the one that was observed. The SDK raises it
  itself when scrolling changed what names the node: a list may draw another row
  into the same widgets, and its "Delete" button then has the same id and is for
  something else.
- Any refusal of a use is raised as itself. Only two are waited out, within
  `timeout`, because nothing was performed: `RateLimited`, and the ask itself
  refused because the node was still in transition, as the rows of a list are
  just after the last `reveal` scrolled it. The SDK asks again once a tree shows
  the node settled and still the one that was observed. It can tell that only
  when `expected_epoch` is the newest tree's; otherwise, and at the timeout, the
  `StaleEpoch` is raised with `in_transition` true. A click is never repeated.

"In view" is judged inside the view and inside every scrolling container the
tree names, so a row hidden under the edge of a list is out of view. A web page's
scrolling box that the tree calls a plain container cannot be told from any
other. Only nodes of the tree can be revealed: a row a virtual list has not made
has no id.

`actuate(reveal(node.id), expected_epoch=...)` is the bare request, for a caller
that wants to wait and look for itself.

### A list longer than its tree: `rows` and `find_row`

A virtualized list has nodes only for the rows near the view, 20 or 30 of 500.
`grant.rows` returns them all, or the page of them that is asked for:

```python
contacts = grant.observe_tree().tree.find("list", "Contacts")
page = grant.rows(contacts, first=0, count=200)
for row in page.rows:
    print(row.index, row.text)
print(page.state, page.total)    # partial 500: a page of a list is not the list
```

Rows that are in the tree are taken from it, and nothing is sent. The others come
in one of two ways, and the SDK picks:

1. **The app hands them over** (`request_rows`). It is asked for its own data, so
   nothing on screen moves and `observe` is enough. Few apps can be asked yet:
   it takes one that describes itself through version 2 of `vitrin-semantic-v1`
   ([page 15](../../docs/protocol/15-vitrin-semantic-v1.md)), as
   `examples/native-demo` does.
2. **The SDK turns the wheel** over the list of any other app, a little less than
   what is shown each time, and joins what it sees by the rows two windows share.
   **That scrolls what the person sees, and an endless feed may load more.** The
   steps are ordinary `move` and `scroll` uses of `actuate_pointer`, recorded as
   what they are. A grant without that verb gets what the tree holds. 500 rows
   took 14 s in GTK 4 and 36 s in Firefox. Afterwards the list is put back where
   it was.

A row the app handed over has `drawn` `False`. It is there to be read: its nodes
have no `bounds`, their ids name nothing in the view, and an act on one is
answered as for a node that is gone. To act on such a row, bring it on screen,
and act on the node it then has:

```python
row = page.rows[-1]
found = grant.find_row(contacts, row.text, first=row.index, put_back=False)
```

An app that can be asked and does not answer raises **`RowsTimedOut`** after some
seconds, which the core counts. The SDK does not turn the wheel over such an app
on its own.

What a result says:

| | |
|---|---|
| `rows` | each with `index` (from 0), `text`, `node`, `nodes` (the row and all in it), `epoch`, the version it was read at and the one to act on it at, and `drawn` |
| `state` | of the **list**. `complete`: these are all of its rows, by the app's own total. `unknown`: it was read from end to end, and the app gives no total to check that with. `partial`: it has, or may have, others |
| `missing` | the rows that were asked for and not read, as `Gap(first, end)` |
| `next` | the `first` to go on with, `None` when nothing is left. A loop over the pages also ends at a `stopped` read, whose `next` is the first row that is missing |
| `stopped` | why a read ended early: `no_pointer`, `physical_input`, `timeout`, `not_followed` (the rows do not follow the wheel), `not_joined`, `changed` (a row stood elsewhere than before, so the list changed while it was read: read it again), `full` (the app handed over as much as one read holds: go on at `next`), `out_of_view`, `gone` |
| `put_back` | whether the list is known to stand where it stood |

When nothing says where the rows belong, as with `observe` alone on a list that
gives no positions, `index` is `None`, `missing` is one `Gap(None, None)`, and
`rows` are the first `count` that were read, wherever `first` is.

A person comes first. The core refuses an act for half a second after a hand was
on the realm's input. The read ends at that refusal with the rows it has, and
leaves the list to them. So that a short touch is not missed, the pointer is put
where it already is some twice a second while the SDK waits, and the record shows
those `move`s. A grant with less than some three uses a second, or a tree that
takes over half a second to read, can still miss one: the core refuses what is
sent during it, and the read goes on after.

`grant.find_row(contacts, "Ada Lovelace")` stops at the first row that says so.
It always turns the wheel for rows that are not in the tree: a row is looked for
to act on it, and for that it has to be on screen.
`match` is the whole text of the row or of a node in it, or a callable that gets
the `Row`. To act on the row, leave the list there:

```python
found = grant.find_row(contacts, "Ada Lovelace", put_back=False)
if found.row and not found.read.stopped:
    grant.click(found.row.node, expected_epoch=found.row.epoch)
```

A web list has rows in the tree that are drawn past the edge of its box, and the
tree does not say where that edge is: a click on one lands on what is below the
list. So with `put_back=False` the wheel is turned until the match is near the
middle of the rows, also when it was in the tree from the start, and then the app
is asked to show it (`reveal_node`): a box can show less than half of the rows.

No match means that there is no such row only when `found.read.state` is
`complete`.

- A list out of view gives `out_of_view`: `reveal` one of its rows first.
- Qt Quick's `ListView` does not tell the accessibility bus of the rows a scroll
  brings, so it reads as `partial`, `not_followed`.
- A GTK 4 before 4.22 and many web lists give no total. Each end is then found by
  turning the wheel against it, which takes some 5 s an end.
- A short list that gives no total, fills its box and scrolls nowhere is
  `partial`, `not_followed`: one whose tree does not follow looks the same.
- In a list that gives no positions, windows are joined by what the rows say.
  Where all the rows two windows share say one and the same thing, the read
  goes back for a better place to join them, and ends as `not_joined` without one.
- Refusals are raised as themselves, but for `RateLimited`, which is waited out,
  and `Preempted`, which is `physical_input`. The list then stays where it is.

**The PRD's lines are running code.** `examples/prd-18/steps_4_5.py` carries
§18 steps 4 and 5 verbatim. `tests/test_prd_18.py` cuts the same lines out
of `docs/PRD.md` and fails if the two differ in either direction, and runs
them against the mock core. P2.3.7's gate runs them against the real chain.

## Layout and launching (wire version 2)

Three of the four facets this SDK mints structurally on a resolved grant —
lazily, because `request_grant`'s five `new_id` arguments are frozen forever
and every facet added after version 1 arrives as a mint on the grant. The
fourth is the powerbox, in the next section. A fifth exists on the wire,
`vitrin_egress`, and has no encoder here: an agent can petition for `egress`
over `resource="net:HOST:PORT"`, or over `resource="egress_template:NAME"` for
a list the operator wrote in `realm.toml`, which lets the realm's app connect
there, and cannot ask this SDK for a connected socket of its own.

```python
grant.focus()                    # vitrin_layout_focus.focus — fire-and-forget
grant.set_fullscreen(True)       # vitrin_layout_arrange.set_fullscreen — likewise
realm_id = grant.launch()        # vitrin_launcher.launch — reply-bearing
conn.sync(grant)                 # the barrier where a fire-and-forget refusal surfaces
```

Three things about these that a caller has to know rather than discover:

- **`focus` and `set_fullscreen` are fire-and-forget.** Neither reports what it
  did — `vitrin_layout_focus` deliberately offers no read of which realm holds
  the output. A refusal arrives on the *grant* and surfaces at the next
  `sync(grant)` or reply-bearing call.
- **`launch()` takes no arguments and cannot.** Which program runs is fixed by
  the realm template the grant addresses, in front of the human on the consent
  card, never by an argument here. The returned id is **opaque**: pass it to
  `get_realm`, do not parse or predict it.
- **A launch confers nothing over what it launched.** Observing or actuating
  the new realm is a separate petition, and a separate prompt.
- **`conn.attention_count`** counts `vitrin_principal.attention` events — the
  human tapped the core's attention key. It confers nothing and is deliberately
  a count rather than a callback: send the request you had already staged and
  show the `Preempted` refusal if you lost the race.

[`examples/shell/`](../../examples/shell/README.md) is the worked example, and
also the argument for why a client holding these verbs is still not a desktop
shell.

## Designation: asking a human for a file (wire version 2)

`designate.file` is authority to **ask**, never authority over any file the
agent can name. There is no request that says which file is wanted: the ask
raises the core-drawn picker, the human chooses in front of the trusted
indicator, and what crosses the wire is a **file descriptor**. The path never
crosses the wire in either direction.

```python
grant = conn.request_grant(realm="realm-0", verbs=("designate.file",))
grant.await_consent()

answer = conn.request_file(grant, write=True)   # blocks: a human is deciding
if isinstance(answer, DesignatedEvent):
    data = os.pread(answer.fd, 4096, 0)         # positional I/O: see below
    os.close(answer.fd)                         # yours to close
else:                                           # PowerboxRefusedEvent
    print("not this time:", PowerboxRefusal(answer.code).name)

subtree = conn.request_dir(grant)               # one directory fd, not a batch
```

Four things a caller has to know rather than discover:

- **The descriptor is yours to close.** Ownership transfers on receipt and
  nothing in this SDK closes it for you. It is the only resource this SDK ever
  hands over — `Frame` is deliberately the opposite (close-after-copy, nothing
  owed), and a designation cannot be, because the descriptor *is* the payload.
- **`name` is display-only and there is no path to be had.** It is a basename,
  carried so a client can say what it was given. Re-opening "the file called
  that" is a different act from using this descriptor, and it reintroduces
  exactly the race the descriptor closed — between the human's confirmation and
  your open, the name can come to mean a different file. (The path is not
  secret: whoever holds the descriptor can read it out of `/proc/self/fd`. It
  is withheld so no path is ever part of the interface's contract.)
- **Both copies of a file share one file offset.** The same descriptor goes to the agent
  and to the realm's shim; the core resolves the human's choice once and sends
  it twice, and `SCM_RIGHTS` installs descriptors onto the **same open file
  description**. A `read` by one moves the other's cursor. Use
  `os.pread`/`os.pwrite`. `os.dup` does not help — it is another descriptor onto
  the very description being shared. A **directory** goes to the agent only: the
  realm's app is never sent one, because it could follow `..` out of its realm.
- **A narrowed `mode` is an approval.** `write=True` is what the ask is *for*
  and which picker chrome the human sees; the answer's `mode` is the
  **effective** access they approved. A `request_file(write=True)` answered
  `READ` is a file the human deliberately handed over read-only, not a failure.

**A refusal is a value, not an exception.** `PowerboxRefusedEvent` is
*returned* — a human declining to hand over a file is the system working, and an
agent that raised on it would be treating the human as a fault. The refusal that
*is* raised is the other one: `refused(designate_file, …)` on the grant, from
the enforcement chokepoint, which answers whether this grant may ask at all and
surfaces as the usual typed `GrantRefused` subclass. Keeping them apart is what
lets a client tell "the human said no" (worth asking again) from "your grant
expired" (not).

**There is no client-side timeout, and none may be added.** The core bounds the
wait on the deployment's own deadline and answers `timed_out`; a second timeout
here would race it and could abandon a descriptor the core was about to deliver,
leaking it for the connection's life. Nor should designation asks be pipelined:
the protocol permits it, the reference core does not yet keep request-order
pairing for them, and the refusal terminal carries no designation id to re-pair
with — so this SDK's blocking one-ask-at-a-time shape is the shape to keep.

Whether a deployment serves `designate.file` at all is a property of that
deployment (it needs a picker, and realms confined well enough to be held to what
the human approved). The reference core has served it since P2.6.6, and refuses
it at `--isolation=off` and `--landlock=off`. A core that does not serve it
answers the petition `unsupported` (`GrantUnsupported`), which is a recoverable
answer, not a dead socket.

## Test-vector sharing (decision)

The repo's golden-bytes corpus lives in
`crates/vitrin-protocol/tests/golden.rs`, mirrored byte-for-byte by
`shim/tests/test_golden_frames.c`. The Python suite
(`tests/test_golden_vectors.py`) is the **third copy of the same
written-down bytes**: each implementation must match the frames as written
down independently — never each other's encoder output — so a symmetric
codec bug cannot hide. This follows the pattern the C side already
established; a generated shared JSON corpus (via `vitrin-scanner`) remains
an option once the vector set grows past hand-copy size, and would be a
`track:protocol`/`ci-docs` change. When editing any golden frame, update
all three files (each cross-references the others).

One qualification, stated because "third copy" is a claim about the other two:
the **version-2 layout and launcher vectors** added by WS-E.1.5 are Python-side
only. The shim speaks the shim class and never those four principal-facing
interfaces, and the Rust side's coverage of them is the fuzz decoder table plus
the mock-free gates — so there is no third copy to keep in step, and
`tests/vectors.py` says so where they are defined rather than leaving a reader
to infer it from the file they appear in. They are still written down from the
IDL and never copied out of `vitrin_os.messages`, which is the property that
makes a golden vector worth having at all.

The mocked-server flow tests (`tests/mock_server.py`) additionally build
their scripted frames with a local, struct-level encoder in
`tests/vectors.py` that is independent of the SDK's own codec.

## Running tests

```sh
python -m pip install -e 'sdk/python[dev]'
python -m pytest sdk/python/tests
```

Optionally `python -m pip install pillow` first: it enables the
independent-decoder PNG test (test-only; the SDK itself never uses Pillow —
without it that one test skips and everything else still runs).

### Skips are classified, and enforced under CI

`tests/conftest.py` carries the pytest half of issue
[#288](https://github.com/vitrin-os/vitrin-os/issues/288). Every skip must
carry `@pytest.mark.capability("<class>")` naming the machine state it
describes; an unclassified skip **fails the run**, so a newly skipping module
cannot join a passing suite unnoticed. Each class has a require-variable
(`VITRIN_REQUIRE_PILLOW`, `VITRIN_REQUIRE_IDL`) that *excuses* rather than
requires: under CI a skip is a failure unless the job sets that variable to
`0`, so a typo in a workflow turns a job red rather than quietly switching
the gate off. `VITRIN_MIN_TESTS` is the collection floor — a suite that
collected nothing exits 0, and "0 skipped" over it would be a claim about
tests that did not run. Under CI it is **required, and may not be `0`**: a
floor of zero is met by a run that collected nothing, which is the hole the
floor exists to close rather than a way to opt out of it. A value that is not
a non-negative integer is rejected before the first test runs, not halfway
through a hook.

Running the suite on your own machine is unaffected: off CI, with no
variable set, nothing is required, there is no floor, and a Pillow-less box
still skips that one test. What this measures is whether tests ran — not
whether they assert anything.
