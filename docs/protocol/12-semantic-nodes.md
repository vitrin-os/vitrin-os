# Semantic nodes — the node schema

**Not an interface page.** This page is normative for the vocabulary of a
surface's semantic tree: what a node's role and states may be, how their values
are allocated, which external schema they are pinned to (P2.1.1), and the
**payload**: the serialization a tree travels in over an fd (P2.1.2), whole or
as a delta against a tree the reader holds (P2.2.2). Its enums
live on [`vitrin_view`](./06-vitrin_view.md) (`node_role`, `node_state`,
`node_property`, `tree_format`). The messages that carry a payload are on the
interface pages that own them:
[`vitrin_shim_surface.push_tree`](./10-vitrin_shim_surface.md#push_tree-since-2),
[`vitrin_view.observe_tree`](./06-vitrin_view.md#observe_tree-since-2) and
[`vitrin_view.tree_ready`](./06-vitrin_view.md#tree_ready-since-2).

> Framing, object-id allocation, the error taxonomy and the growth rules are
> defined once on the [conventions page](./00-conventions.md). Where this page
> and the IDL's `<description>` text disagree, **the IDL wins**.

## The schema is AccessKit's, pinned to one version

The node model is **AccessKit's**, adopted as the normative baseline and pinned
to one exact crate version: **`accesskit` 0.25.2**. AccessKit is the schema
that Newton and COSMIC adopt, derived from Chromium's accessibility tree
([PRD](../PRD.md) Doc 2 §6.1). Vitrin extends it in a reserved namespace (below)
and does not fork it.

**AccessKit is the schema; AT-SPI2 is the Phase-2 source.** Nothing on this page
is a transport claim. In Phase 2 a tree reaches the core from the app's own
AT-SPI2 stack, over the shim's private bus, and the shim normalizes it to this
schema (P2.1.3–P2.1.5). An app built on AccessKit, a GPUI app for example, also
reaches Vitrin through AT-SPI2 in Phase 2, through AccessKit's own AT-SPI
adapter. A native path that carries a tree without AT-SPI is E2.5's:
[`vitrin-semantic-v1`](./15-vitrin-semantic-v1.md), a Wayland extension
through which an app hands its shim a payload in the format below, which the
shim relays unchanged. "The AccessKit bridge" therefore names the schema the
bridge normalizes to, not a protocol it speaks.

**Where the pin is recorded, and what holds it.** Three places, and they must
agree:

- `protocol/accesskit-map.txt`, the mapping table: its `pin accesskit 0.25.2`
  line;
- `crates/xtask/Cargo.toml`: `accesskit = { version = "=0.25.2", ... }`, an exact
  requirement, so Cargo fetches that version and `Cargo.lock` pins it by
  checksum;
- `Cargo.lock`.

`cargo xtask semantic-map --check` fails when they disagree. It then reads the
pinned crate's **own source**, located through `cargo metadata`, and checks the
table against it (below). Nothing in this repository restates AccessKit's
vocabulary, so the table cannot drift from a copy of it.

## Roles: `vitrin_view.node_role`

Every variant of the pinned version's `accesskit::Role` is a `node_role` entry,
**one to one**, in AccessKit's declaration order: 182 entries, from
`unknown` (0) to `terminal` (181). Names are AccessKit's variant names in
`snake_case` (`PasswordInput` is `password_input`).

The whole vocabulary is adopted on purpose. Merging roles now (every text input
into one, say) would be irreversible in one direction only: a merged
distinction can come back only as a new entry, and entry values are immutable
forever ([§7.4](./00-conventions.md#74-growth-rules-wayland-style)). Some of the
distinctions matter for authority, not just for search. A grant's consent text
and an agent's policy may need to tell a `password_input` from a `text_input`.

**The values are Vitrin's, not AccessKit's.** `Role` is `#[repr(u8)]` and its
discriminants move when AccessKit inserts a role. Vitrin's values never move.
A later pin **appends** the roles it adds, in the derived range, and keeps every
existing value.

## States: `vitrin_view.node_state`

A node carries a **set** of states; a state absent from the set is false. The
values are **identifiers, not bit positions**. They are sparse by design (the
extension namespace starts at `0x8000`), so a payload MUST carry a node's set as
a list and MUST NOT encode it as a fixed-width mask.

AccessKit has no state enum. Its states live in five places, and the mapping
table covers all five:

| Where AccessKit keeps it | Table key | Vitrin states |
|---|---|---|
| the boolean node flags (`Flag`, 18 in 0.25.2) | `flag:<Variant>` | `disabled`, `read_only`, `required`, `hidden`, `modal`, `busy`, `visited`, `multiselectable`, `invalid_grammar`, `invalid_spelling`; eight flags unmapped |
| `toggled` (`Toggled`) | `toggled:<Variant>` | `False` → `checkable`, `True` → `checked`, `Mixed` → `mixed` |
| `invalid` (`Invalid`) | `invalid:<Variant>` | `True` → `invalid`, `Grammar` → `invalid_grammar`, `Spelling` → `invalid_spelling` |
| `Option<bool>` properties (`expanded`, `selected`) | `bool:<Property>:true\|false` | `false` → `expandable` / `selectable`, `true` → `expanded` / `selected` |
| the tree's focus (`TreeUpdate::focus`) | `tree:focus` | `focused` |

**Implied states.** `checked` and `mixed` each imply `checkable`; `expanded`
implies `expandable`; `selected` implies `selectable`. A normalizer MUST emit the
implied state with the one that implies it, so that `find` by `checkable` finds
every toggle, whatever its value.

**Unmapped flags.** Eight flags have no Vitrin state: `LiveAtomic`,
`TouchTransparent`, `Italic`, `ClipsChildren`, `IsLineBreakingObject`,
`IsPageBreakingObject`, `IsSearchMatch` and `IsSuggestion`. Each is a text-style,
layout or screen-reader navigation hint rather than a state of the node, and the
table gives each its reason on its `unmapped` line. Mapping one later is an
appended entry, not a change.

## Values: the derived range and the Vitrin extension namespace

One rule for every enum of the node schema: `node_role`, `node_state` and
`node_property`.

| Values | Meaning |
|---|---|
| `0` – `0x7fff` | **AccessKit-derived.** For roles and states, every value here is the target of at least one line of the mapping table. For properties, every value here names the AccessKit property it carries (§ the payload). A later pin appends here. |
| `0x8000` – `0xffff` | **The Vitrin extension namespace**, for what AccessKit does not carry. No mapping-table line may target it. |
| above `0xffff` | Reserved. |

The lint enforces both directions. A derived-range value that no AccessKit
entry produces is red, because it belongs in the extension namespace, and a
table line that targets the extension namespace is red.

### Reserved now, because a slot missed here costs a schema extension later

[02-phase-2-semantic-epochs.md](../plan/02-phase-2-semantic-epochs.md) §3's
serialization point #1: a slot missed here costs a `since`-gated schema
extension after golden delta vectors have shipped. Three are reserved:

| Slot | Where | For | Meaning |
|---|---|---|---|
| `in_transition` | `node_state` `0x8000` | E2.3 (P2.3.4) | the node is mid-transition (an animation, a reflow) and its geometry is not final. A node-addressed actuation aimed at it is answered [`vitrin_grant.stale`](04-vitrin_grant.md#stale) whatever its epoch, with `retry_after_epoch` naming when the core expects it to settle. The reference shim sets it from the relayout sweep that finds the node moved until two sweeps in a row find it where it was (`shim/include/a11y.h`, IN TRANSITION); entering or leaving it moves no node epoch |
| `synthetic` | `node_state` `0x8001` | E2.4 (Q3) | the node was inferred from pixels by the VLM fallback, not reported by the app; an agent sees it only with `accept_synthetic` |
| `confidence` | node property id `0x8000` | E2.4 (Q3) | the inference confidence of a `synthetic` node |

`confidence` is a property, not a state. P2.1.1 reserved the id `0x8000` for
it, and P2.1.2 allocated it there as `node_property.confidence`; no other
property may take it.

## The payload: `canonical_v1`

The serialization a tree travels in: [`tree_format`](./06-vitrin_view.md#tree_format)
`canonical_v1` (1). It is **length-prefixed** (a reader can skip what it does
not know) and **canonically ordered** (one tree has exactly one encoding), so
that two producers of the same tree produce the same bytes. That byte-equality
is what E2.5 turns into a test (C6), and what P2.1.5's shim serializer and
P2.1.7's SDK deserializer are held to by golden vectors.

All integers are **little-endian**, like the wire. `u32` is unsigned, `i32`
two's complement. There is no padding anywhere.

**Header**, 16 bytes:

| Field | Type | Meaning |
|---|---|---|
| `magic` | 4 bytes | ASCII `VTRE` (`56 54 52 45`) |
| `format` | `u32` | `1`, the `tree_format` value, repeated so a payload read from an fd describes itself |
| `node_count` | `u32` | number of node records that follow |
| `root` | `u32` | the root node's `id`; `0` if and only if `node_count` is `0` |

**Node records**, `node_count` of them, in **strictly ascending `id`** order:

| Field | Type | Meaning |
|---|---|---|
| `record_len` | `u32` | bytes in this record after this field |
| `id` | `u32` | nonzero, unique within this payload. Identity across trees is E2.2's, and it is core-owned: in what a core serves, the same id in two versions of a view's tree is the same node, which is what [a delta](#the-delta-payload) rests on |
| `role` | `u32` | a `node_role` value |
| `record_flags` | `u32` | bit 0: the node has bounds; every other bit MUST be zero |
| `x`, `y` | `i32` × 2 | bounds origin; both `0` when bit 0 is clear |
| `width`, `height` | `u32` × 2 | bounds size; both `0` when bit 0 is clear |
| `state_count` | `u32` | then `state_count` × `u32` `node_state` values, **strictly ascending** |
| `child_count` | `u32` | then `child_count` × `u32` child ids, **in document order** |
| `property_count` | `u32` | then that many properties in **strictly ascending id**: `id` (`u32`), `len` (`u32`), `len` bytes |

Bounds are in the surface's buffer coordinates, the space of `attach` and
`damage`, and they are served that way: `tree_ready` carries the bounds
exactly as the shim pushed them, under the core's ids. The core reads every
record since P2.2.4, and since P2.2.6 it translates bounds to the realm
view's coordinates, the space of `frame_ready` and of actuation, for one
purpose only: deciding what a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix)
covers. The translation is the surface's placement in the view, the one the
compositor draws with and the input router maps a pointer with, and each
node's bounds are clipped to the surface first. The served tree is not
translated, and this page promises a client nothing about view coordinates.

**Properties**, `node_property`:

| Property | Id | Value | AccessKit property it carries |
|---|---|---|---|
| `name` | `1` | UTF-8, at most 4096 bytes, no NUL | `label` |
| `description` | `2` | UTF-8, at most 4096 bytes, no NUL | `description` |
| `value` | `3` | UTF-8, at most 4096 bytes, no NUL; a longer text is in [runs](#a-text-over-4096-bytes) | `value` |
| `position_in_set` | `4` | `u32`: a row's place in its list, counted from 0 ([rows that are not in the tree](#rows-that-are-not-in-the-tree)) | `position_in_set` |
| `size_of_set` | `5` | `u32`, on a list or tree: how many rows it has | `size_of_set` |
| `row_count` | `6` | `u32`, on a table or tree grid: how many rows it has | `row_count` |
| `confidence` | `0x8000` | 1 byte, reserved for E2.4 | none: Vitrin extension |
| `source_key` | `0x8001` | 1 to 255 opaque bytes (§ the source key) | none: Vitrin extension. AccessKit's nearest equivalent is its `NodeId`, which is the key of a tree update, not a property |
| `children_omitted` | `0x8002` | `u32`, never 0: how many children of this node the producer left out | none: Vitrin extension |

AccessKit carries far more properties than these: text layout, the rest of the
table metrics, live-region settings and more. The rest are added by appending ids
when a consumer needs one. A reader **skips** a property id it does not know,
which is what lets the set grow inside `canonical_v1`.

### A text over 4096 bytes

A `value` holds a node's **whole** text or is not there. A text of more than
4096 bytes is in the node's **runs** instead (P2.2.9): the node has no `value`,
and its first children are `text_run` nodes whose `value`s, joined in document
order, are the text byte for byte.

**A run** is a `text_run` node with no bounds, no states, no children and no
`name`. It has a `value` of 1 to 4096 bytes and, where its parent has a
`source_key`, one of its own. A node's runs come before its other children. A
`text_run` child with a name or bounds is an ordinary node, one the app
described, and a reader does not join it to its parent's text.

**Reading a text.** A node's text is its `value` if it has one. Otherwise it is
the `value`s of its children, joined, from the first child on and as far as they
are runs. A reader MUST NOT read anything into where one run ends and the next
begins: a producer may cut the same text in other places.

**A text that is cut says so.** The last run of a text its producer does not send
whole has **no `value`**. So an agent that finds a run without a `value` holds
the start of the text and not all of it, and one that finds none holds all of
it. The reference shim's mirror holds at most 1 MiB (1 048 576 bytes) of a text,
cut at a character boundary, and marks every longer one. It marks a text the
payload has no room for too: under the 16 MiB and 65 536 nodes a payload may
have, the other nodes and the first 4096 bytes of each text come first, and the
runs after those get what is left, in document order. A shim MUST NOT send a node
and leave out the start of its text: a node it has no room for goes whole.

`name` and `description` have no runs. One over 4096 bytes is cut there, at a
character boundary, and nothing marks it.

**Where the reference shim cuts.** It keeps each text's runs from one tree to the
next, so an edit changes the runs it touches and none after them, and a delta
carries those alone: a small edit within a line changes one run, or two where it
splits one. A new cut is after a line break where one is in reach, and never
inside a character. None of this is owed to a reader, but a shim that cut every
4096 bytes from the start would send the rest of the text again for each letter
typed at its beginning.

**Acting on a long text.** A run is how a text is carried, not an element. An
agent acts on the node the runs belong to: a run has no bounds, so
[`click_node`](07-vitrin_actuator_pointer.md#click_node-since-2) has no point to
click on it, and it never holds focus, so
[`type_into`](08-vitrin_actuator_text.md#type_into-since-2) has no target in it.
Both are answered `stale`. A
[`reveal_node`](07-vitrin_actuator_pointer.md#reveal_node-since-2) of a run
scrolls nothing, because a run is no object of the app's. The core compares a
text target's **whole** text from tree to tree: its `value`, and the `value`s of
all its `text_run` children, the app's own among them. An edit in any of them
moves the epoch of the node, exactly as an edit of its `value` does, and other
cuts of the same text move nothing. What the core is not sent it cannot compare:
an edit wholly past the cut of a marked text moves no epoch.

### Rows that are not in the tree

Most toolkits make accessibility nodes only for the rows they have drawn. Of a
list of 10,000 rows GTK 4 gave 29, Chromium and Firefox 30 and Qt QML 39
(measured December 2026). No producer can invent the others, so an agent that
finds nothing in such a list has to be able to tell "there is no such row" from
"the row is not in the tree". Two things tell it (P2.1.12): how many rows the
app says there are, and a mark where the producer itself left something out.

**A row** is a node of role `row`, `list_item`, `list_box_option` or
`tree_item`. **A list** here is a node of role `list`, `list_box` or `tree`
(which carries `size_of_set`) or `table`, `grid` or `tree_grid` (which carries
`row_count`). A row belongs to the nearest list or row above it, whatever plain
nodes, such as a `group`, lie between. A row that has rows of its own, as in a
tree, carries their total in a `size_of_set` of its own.

- **`size_of_set` and `row_count`** are how many rows the app says the list has,
  drawn or not. As in AccessKit they are on the list, where ARIA and AT-SPI2
  repeat `setsize` on every row.
- **`position_in_set`** is a row's place among all the rows of its list, counted
  from **0**, as in AccessKit. ARIA and AT-SPI2 count from 1. A place in one of
  several groups that each number their own rows is not one, and is not sent.

**A total is what the app says, never a count of what is there.** A producer
MUST NOT send a total that somebody made by counting the rows in the tree. Such
a number equals the rows given by construction, so it would make every list with
missing rows look whole. Browsers make one: for a list whose page declares no
total, Firefox reports the number of elements in the page, in the same attribute
and form as a declared one. So for a list of a web page the reference shim sends
a total only when it is **larger** than the rows given, which no count can be,
and sends the positions only with it. A web list that is whole therefore carries
no total.

**`children_omitted`** is the producer's own statement about its own cut: this
node has so many children that are not in the payload. It is on every node that
lost one, whatever its role, and a node that lost none does not have it. The
reference shim sets it where its mirror stopped at 65 536 nodes or at 256 levels,
where a payload reached its bounds, and on a very large list it is still reading.
A child the app lists twice is in the tree once and is not omitted.

**Reading a list.** With `n` the rows of the list that are in the tree:

| The list | What an agent knows |
|---|---|
| has `children_omitted`, or a node under it does that belongs to no nearer list or row | **partial**: rows may be missing |
| has cells as its own children and no row (GTK 3 gives a tree view so) | **unknown**: its rows cannot be counted |
| has a total larger than `n` | **partial**: `n` of the total |
| has a total equal to `n` | **complete** |
| has no total, or one smaller than `n` | **unknown**: MUST NOT be taken for complete |

A tree is a cut one if any node in it has `children_omitted`. Both numbers are
the app's own words, read at one moment: a reader MUST NOT reject a payload in
which a position is not below its list's total, and MUST NOT take a total for
authority over anything. None of these properties is target-invalidating: a list
that grows by a row leaves the epoch of every other row alone.

**What the reference shim reads.** Over AT-SPI2, for a list or a row only: the
object attributes `posinset`, `setsize` and `child-item-count`, and the Table
interface's `NRows`. The total is the largest of them, except that a table
row's `child-item-count` is not read: Firefox counts its cells there. Where the
rows of one list disagree about it, as in a list of several groups that each
number their own rows, it is sent only if it is larger than the rows given. It
asks a list for `ChildCount` before its children, and reads one of over 4096 in
parts, a tree going up after each part: one Qt call for the 1,000,000 rows of a
list took 9.8 seconds, in which the app did nothing else.

**Asking for them.** An app that hands its own tree to its shim may also hand
over rows it has not drawn, when an agent asks with
[`vitrin_view.request_rows`](06-vitrin_view.md#request_rows-since-2) (P2.5.7).
They come in this same payload, as a full tree of their own whose root stands
for the list ([`rows_ready`](06-vitrin_view.md#rows_ready-since-2)). Two things
mark them as not drawn, and a reader needs no third: no node of it has bounds,
and every id in it is `0x80000000` or above. **The core never gives a node of a
view's tree an id from that half of the range**, so an act that names such a row
finds no node, and a row is acted on only once it is on screen and has a node in
a tree.

### The source key

`source_key` is the shim's own name for the **source node** a record was
made from: the object in the app's accessibility stack, not the record. It
lets the core tell, from one tree to the next, that two records came from
the same source node (P2.2.1). Node identity across trees is the core's: the
core assigns the ids it serves and decides what carries an id forward. The
source key is one piece of evidence for that decision. It is not an id, and no
principal names a node by it: an agent uses the core's id. The core hands the
key back, unread, to the shim that sent it, when an agent asks for the node to
be brought into view
([`vitrin_shim_seat.reveal_node`](11-vitrin_shim_seat.md#reveal_node), P2.3.9)
or for rows of the list that the node is
([`vitrin_shim_surface.request_rows`](10-vitrin_shim_surface.md#request_rows-since-2),
P2.5.7).

- **Opaque, compared only for equality.** A reader MUST NOT parse it. Two
  records carry the same source node exactly when their keys are equal byte
  for byte, and only within **one shim connection**. A shim that dies and is
  replaced starts a new key space, and the core never matches a key across
  the two.
- **What the reference shim sends.** For a node read over AT-SPI2, the bytes
  of the accessible's bus name, one `0x00` byte, then its object path: the
  pair the collector's mirror is keyed by. AT-SPI vocabulary does not cross
  the TCB boundary this way: the core never reads the bytes, it only
  compares them. A node whose pair is over 255 bytes is sent without a key.
  A [run](#a-text-over-4096-bytes)'s key is its parent's, one `0x00` byte, then
  the run's number in decimal: the number a run keeps from tree to tree while
  its text stands, or `0` for the one that says the text goes on. A run whose key
  would be over 255 bytes, or whose parent has none, is sent without one.
- **Optional, and unique when present.** A record may carry no key, and a
  shim that has none for any node sends none. A shim MUST NOT send the same
  key on two records of one payload. A core that receives a duplicate treats
  every record carrying it as keyless. It does not reject the payload,
  because a keyless record is still a valid record. A node without a usable
  key cannot be named to the shim, so a `reveal_node` or a `request_rows` of it
  reaches no app.
- **What it promises, and what it does not.** An equal key says the toolkit
  still holds the same object. It does not say the object still shows the
  same element: a toolkit that reuses an object for another element, or an
  object path for another object, makes an equal key lie. So the core
  carries an id forward on an equal key only when the role is equal too,
  and never on the key alone. An object that shows another element of the
  same role keeps its id, and its epoch moves when the text that names it
  changes, so an act aimed at the element observed before is `stale`
  ([`click_node`](07-vitrin_actuator_pointer.md#click_node-since-2)), and a
  [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix) over it covers
  nothing until that text is back.
  Two different keys say two different objects: the core never carries an id
  from one to the other, however alike the two nodes are.
- **Observers.** The core serves a tree as the shim committed it (P2.1.6),
  so an observer can see this property. It carries nothing an observer can
  use: an observer MUST skip it like any id it does not know, and MUST NOT
  use it as a node's identity. The core may strip it from what it serves.

**What makes a payload well-formed.** A reader MUST reject the whole payload
(fail closed, never "best effort") unless every one of these holds:

1. `magic` and `format` are as above, and the payload's length is exactly what
   the header and the records' `record_len` fields account for;
2. ids are nonzero and strictly ascending, and every `record_len` equals the
   bytes its fields take;
3. `root` is the id of a record (or `0` for the empty tree), and appears in no
   child list;
4. every child id is the id of a record, and every node except the root
   appears in exactly one child list, so the records form one tree with no
   cycle, all of it reachable from `root`;
5. states and property ids are strictly ascending, values are entries of their
   enums or (for properties only) skipped as unknown, and strings are valid
   UTF-8 within their bounds.

**Bounds that hold the core's memory, not just a reader's.** A payload is at
most **16 MiB** (16 777 216 bytes), at most **65 536** nodes, at most **64**
states and **64** properties per node, and at most **524 288** properties in
the whole tree, unknown ones included: eight a node at the node bound. (An
empty property is 8 bytes on the wire and many times that in a reader, so the
size bound alone does not bound a reader's memory.) The core checks the size
first, before it reads a byte, and since P2.2.4 it reads every payload it
latches with the rules above, because it serves deltas between the trees it
stores. How often it reads one is bounded too
([`push_tree`](10-vitrin_shim_surface.md#push_tree-since-2)). A shim that
exceeds a bound or breaks a rule is closed with `invalid_tree`. Readers still
check everything: the core is one reader, not a guarantee to the others.

**The empty tree** is the header alone, 16 bytes: `node_count` and `root` both
`0`. A view for which no tree has been stored serves it, with `tree_ready`
`version` `0`.

**Three worked examples**, which P2.1.5's and P2.1.7's golden vectors restate
byte for byte:

```
empty tree (16 bytes)
56 54 52 45  01 00 00 00  00 00 00 00  00 00 00 00

one button named "OK" at (10, 20), 80 x 30 (70 bytes)
56 54 52 45  01 00 00 00  01 00 00 00  01 00 00 00     header: 1 node, root 1
32 00 00 00                                            record_len 50
01 00 00 00  12 00 00 00  01 00 00 00                  id 1, role button (18), has bounds
0a 00 00 00  14 00 00 00  50 00 00 00  1e 00 00 00     x 10, y 20, width 80, height 30
00 00 00 00  00 00 00 00                               no states, no children
01 00 00 00  01 00 00 00  02 00 00 00  4f 4b           1 property: name (1), 2 bytes, "OK"

a text of 4097 bytes, 4095 "a", a line break and "b", in two runs (4318 bytes)
56 54 52 45  01 00 00 00  03 00 00 00  01 00 00 00     header: 3 nodes, root 1
3f 00 00 00                                            record_len 63
01 00 00 00  1f 00 00 00  00 00 00 00                  id 1, role multiline_text_input (31), no bounds
00 00 00 00  00 00 00 00  00 00 00 00  00 00 00 00
00 00 00 00  02 00 00 00  02 00 00 00  03 00 00 00     no states, 2 children: 2 and 3
01 00 00 00  01 80 00 00  07 00 00 00                  1 property: source_key (0x8001), 7 bytes:
3a 31 2e 32  00  2f 6e                                   ":1.2", NUL, "/n"
41 10 00 00                                            record_len 4161
02 00 00 00  01 00 00 00  00 00 00 00                  id 2, role text_run (1), no bounds
00 00 00 00  00 00 00 00  00 00 00 00  00 00 00 00
00 00 00 00  00 00 00 00                               no states, no children
02 00 00 00  03 00 00 00  00 10 00 00                  2 properties: value (3), 4096 bytes:
61 61 61 ... 61  0a                                      4095 "a" (61), then a line break
01 80 00 00  09 00 00 00                                 source_key (0x8001), 9 bytes:
3a 31 2e 32  00  2f 6e  00  31                           the parent's, NUL, "1"
42 00 00 00                                            record_len 66
03 00 00 00  01 00 00 00  00 00 00 00                  id 3, role text_run (1), no bounds
00 00 00 00  00 00 00 00  00 00 00 00  00 00 00 00
00 00 00 00  00 00 00 00                               no states, no children
02 00 00 00  03 00 00 00  01 00 00 00  62              2 properties: value (3), 1 byte, "b"
01 80 00 00  09 00 00 00                                 source_key (0x8001), 9 bytes:
3a 31 2e 32  00  2f 6e  00  32                           the parent's, NUL, "2"
```

## The delta payload

What an observer that already holds a tree is sent instead of the whole tree
again (P2.2.2): the changes between the tree it holds and the current one.
[`tree_ready`](./06-vitrin_view.md#tree_ready-since-2) sets
[`tree_flags`](./06-vitrin_view.md#tree_flags) `delta` when the payload is one,
and [`observe_tree`](./06-vitrin_view.md#observe_tree-since-2) states when a core
sends one and when it sends a full tree instead (the resync triggers, restated
below). A delta is part of `canonical_v1`, not a second serialization: its
inserted nodes are `canonical_v1` node records, and the same reader rules bind
them.

**Hybrid by design.** A delta has two kinds of content: **structural ops**,
which attach, detach, reorder, reparent, insert and remove nodes, and
**per-node patches**, which change one node's role, bounds, states or single
properties. The structural ops are there for the single-page-app re-render. A
re-render rebuilds a subtree, and sending it as one property patch per
affected node is how a "KB-scale deltas" claim turns into MB-scale traffic
([PRD](../PRD.md) Doc 2 §6.2; [risk R2.2](../plan/02-phase-2-semantic-epochs.md)).
With ops, a removed subtree costs one op whatever its size, a moved one costs
the two edits to the child lists, and only nodes that are really new are sent
whole.

**Ids are the core's.** A delta names nodes by the ids of the trees it joins,
and those ids are the core's stable identities (E2.2, P2.2.1). A node with the
same id in the base and in the result **is** the same node. An id the core has
issued is never issued again within the session. So a delta MUST NOT give a
new node an id the base tree has, not even the id of a node that the same
delta removes. Handing a removed node's id to a new node is how a held
reference re-binds silently, and under a `node:` grant that is an authority
redirection, not just a stale reference.

All integers are little-endian `u32` unless the table says `i32`. There is no
padding anywhere.

**Header**, 24 bytes:

| Field | Type | Meaning |
|---|---|---|
| `magic` | 4 bytes | ASCII `VTRD` (`56 54 52 44`); a full tree's is `VTRE` |
| `format` | `u32` | `1`, `canonical_v1` |
| `base_version` | `u32` | the version the delta applies to: the request's `since_version`; never `0` |
| `version` | `u32` | the version of the result: `tree_ready.version`; at least `base_version` |
| `root` | `u32` | the result's root id; `0` if and only if the result is the empty tree |
| `op_count` | `u32` | number of ops that follow |

**Ops**, `op_count` of them. Each is framed as `op_len` (`u32`, the bytes after
this field), then `kind` (`u32`), then the kind's fields:

| `kind` | Op | Fields | Effect |
|---|---|---|---|
| `1` | `splice` | `parent`, `index`, `delete_count`, `insert_count`, then `insert_count` × `u32` ids | replace `delete_count` children of `parent`, from position `index`, with the listed ids |
| `2` | `remove` | `id` | remove a detached node and its whole subtree |
| `3` | `insert` | `id`, then a node record's fields from `role` to the end of its properties, exactly as above | add a node the base tree does not have |
| `4` | `patch` | `id`, `fields`, then the fields it names, then the property edits | change a node of the base tree in place |

A `patch`'s `fields` word has three bits: bit 0 means a `role` (`u32`)
follows, bit 1 means bounds follow (`record_flags`, `x`, `y`, `width`,
`height`, exactly as in a record), and bit 2 means the node's whole new state
set follows (`state_count`, then the states, strictly ascending). Every other
bit MUST be zero. The property edits come last: `set_count`, then that many
`id`, `len` and `len` bytes in strictly ascending id (the new values), then
`unset_count`, then that many property ids in strictly ascending order (the
properties removed).

**One encoding per delta.** Ops are in **canonical order**: by `kind`
(splices, then removes, then inserts, then patches), and within a kind by
strictly ascending key, the key being `parent` for a splice and `id` for the
rest. So a node has at most one op of each kind, and a list at most one
splice. A delta's order is its order of application.

**Applying a delta.** A reader applies a delta to a copy of the tree it holds,
and keeps the result only if every rule below held. The ops run in their
canonical order:

1. **Splices** edit child lists of base-tree nodes. Every structural move is
   a splice. A reorder is one splice on one list. A reparent is two splices,
   one that detaches the node from its old parent and one that attaches it to
   the new one. Attaching a new subtree is a splice on the node that receives
   it. Ids a splice inserts may be nodes this delta inserts later.
2. **Removes** each take a node that is present and is no present node's
   child, because a splice detached it or because it was the root. The node
   goes with its whole subtree, followed through the child lists as the
   splices left them. So a node detached from a removed subtree before the
   remove survives it.
3. **Inserts** add nodes whose ids the base tree does not have.
4. **Patches** change base-tree nodes that are still present. A patch
   replaces the fields it names, sets and removes the properties it lists,
   and keeps everything else.

Then the header's `root` becomes the root.

**What makes a delta well-formed.** A reader MUST reject the whole delta,
apply none of it, and hold on to its old tree unless every one of these holds:

1. `magic` and `format` are as above, `tree_ready`'s `delta` bit is set, and
   the payload's length is exactly what the header and the `op_len` fields
   account for. An op `kind` not in the table is a rejection, **never**
   skipped: skipping a structural op is a mis-application. (Unknown
   *property* ids inside an insert or a patch are kept, as everywhere.)
2. `base_version` is the version of the tree the reader holds, and it is not
   `0`. `version` is at least `base_version`, and is equal to it only when
   there are no ops.
3. Ops are in canonical order, and no key is `0`.
4. A splice names a node of the base tree. Splices run first, so that node
   is present when the splice runs, and it may be one this delta then
   removes: that is how a node is rescued from a removed subtree.
   `index + delete_count` is at most the length of its list. It deletes or
   inserts at least one id, and inserts no `0`.
5. A remove names a node that is present and is no present node's child.
6. An insert's id is not the id of any node of the base tree, and its record
   passes every record rule of a full tree.
7. A patch names a node of the base tree that is still present and that this
   delta did not insert. It changes at least one thing. It sets no property
   it also unsets. It unsets only properties the node has. Its role, states
   and property values pass the same rules as a record's.
8. The result passes every rule of a full tree (the list above), with its
   bounds: one root, every other node in exactly one child list, no child id
   that names no node, no cycle, all of it reachable from `root`.

Rules 4, 5 and 7 are what bind a delta to its base beyond the version number.
A delta computed against a different tree unsets a property that is not
there, removes a node that is still attached, or splices past the end of a
list, and is refused, not applied. A refused delta costs the reader one more
round trip: it asks again with `since_version` `0` and gets the full tree.
Nothing is lost except the bytes the delta saved.

**When a full tree is sent instead: the resync triggers.** `observe_tree` is
normative for these, and this page restates them. A core MUST serve a full
tree when, and only when, one of them holds, and a delta otherwise:

1. `since_version` is `0`;
2. `since_version` is not a version this `vitrin_view` object was served, or
   the core no longer retains the tree it served at that version. The core
   states its retained history's two bounds, a version count and a byte
   budget, and when either is exceeded it drops the oldest version rather
   than growing (P2.2.4; the reference core's are on
   [`observe_tree`](06-vitrin_view.md#observe_tree-since-2): 8 past trees
   and 16 MiB per view, and the last 8 versions served per view object);
3. the tree served at `since_version` describes another surface than the one
   the view shows now, so no node id carries over;
4. the delta has at least one op and its encoding is not smaller than the
   current tree's full encoding.

The list is closed: a core does not resync on a heuristic. `since_version`
equal to the current version is answered with the **empty delta** (the header
alone, no ops), never with a full tree, even when the full tree is smaller
(the empty tree is 16 bytes, the empty delta 24). `since_version` greater than
the view's current version names a version the view never had, and it is
fatal `invalid_argument`.

**The bit's name.** The Phase-2 plan's P2.2.2 row calls the
distinguishing bit `full_tree`. P2.1.2 reserved it with the opposite sense, as
`delta`, and that is the sense specified here. A core that predates deltas
sends a zero `flags` word, and a zero word has to mean "full tree" for that
core to stay correct.

**What a delta does not carry: a digest of its result.** A reader cannot
compare the tree it rebuilt with the core's tree byte for byte, and it does
not need to on any path this page has a rule for: rules 1–8 reject every
delta computed against a different base that they can observe. A digest
would also catch a bug in the differ or the applier. That needs the same hash
function on both sides: the core's journal uses BLAKE3, and the Python SDK
takes no non-stdlib dependency (D8). It is recorded as an open question, not
decided here. Adding a digest later changes the header, so it would be a new
`tree_format` entry, not a change to `canonical_v1`.

**The reference implementation** is `crates/vitrin-protocol/src/tree.rs`: a
strict reader and a canonical writer for both payloads, an applier, and the
reference differ. Its property test
(`crates/vitrin-protocol/tests/tree_delta.rs`) holds
apply(diff(old, new), old) == new over 10 000 fuzzed tree pairs covering
every structural event above. Beside it is a hand-built adversarial set,
each case refused by the rule it breaks: an id-reuse attempt, cycle attempts
(a node under its own descendant, a node listing itself, the root under a
descendant), a reparent that only attaches or only detaches, a remove of an
attached node, and splices past a list's end. A whole-tree reparent under a
new root is not pathological. It is one insert and a new `root`, and it is
asserted to apply exactly.

**Two worked examples**, restated byte for byte by that test. Both apply to
the one-button tree above, held at version 3:

```
nothing changed between version 3 and version 5 (24 bytes)
56 54 52 44  01 00 00 00  03 00 00 00  05 00 00 00     "VTRD", format 1, base 3, version 5
01 00 00 00  00 00 00 00                               root 1, no ops

the button renamed "Done" at version 4 (60 bytes)
56 54 52 44  01 00 00 00  03 00 00 00  04 00 00 00     "VTRD", format 1, base 3, version 4
01 00 00 00  01 00 00 00                               root 1, 1 op
20 00 00 00                                            op_len 32
04 00 00 00  01 00 00 00  00 00 00 00                  patch, id 1, fields: none
01 00 00 00  01 00 00 00  04 00 00 00  44 6f 6e 65     set 1 property: name (1), 4 bytes, "Done"
00 00 00 00                                            unset none
```

## The mapping table and its lint

`protocol/accesskit-map.txt` is the checked-in, machine-readable table. Each
line is one of `pin accesskit <version>`, `role <Variant> <node_role entry>`,
`state <key> <node_state entry>` or `unmapped <key> <reason>`. It may map many
AccessKit entries to one Vitrin entry (`flag:IsSpellingError` and
`invalid:Spelling` both give `invalid_spelling`), and never one entry to two.

`cargo xtask semantic-map --check` runs in CI and fails when:

1. an entry of the pinned AccessKit version is in **neither** set, or in both,
   or twice;
2. a line names an entry the pinned version does not have;
3. a target is not an entry of the IDL enum it names, or lies in the extension
   namespace;
4. a derived-range IDL entry is the target of no line;
5. the pin disagrees between the table, xtask's manifest and `Cargo.lock`.

**Moving the pin** is one change: bump the exact requirement in
`crates/xtask/Cargo.toml`, run the lint, and append to the table and to the
two IDL enums until it is green. Renumbering is never the fix. If AccessKit
removes or renames a variant, the old Vitrin entry stays (values are
immutable), and its table line moves to whatever the new version calls it. If
AccessKit starts keeping states somewhere new, the lint's parser has to learn
the new place first. A sixth place it does not know about is invisible to it.

## The dependency risk, restated

[PRD](../PRD.md) Doc 2 §6.1 states this risk, and it is quoted here rather than
paraphrased, because this page is where it bites:

> **Dependency risk, stated up front.** This pillar rests on work that is
> neither finished nor ours. Newton's protocols are "not yet finalized" (§2, per
> LWN's OSSNA 2024 coverage, with prototype implementations only); the AccessKit
> schema we normalize toward is still evolving; and the AT-SPI2 fallback is the
> unmaintained path we are explicitly trying to leave. If those schemas move, our
> node model moves with them. That is an accepted cost of betting on the
> ecosystem's direction rather than inventing a ninth accessibility schema — but
> it means the semantic pillar's schedule is not fully under this project's
> control, and a reader should weight it accordingly against the capability model
> (§4–5), which depends on nothing external.

What it means for this schema in particular:

- **The pin is a version, not a range**, and the schema is tracked as a moving
  dependency in WS-A's standards-liaison table
  ([10-workstream-spec.md](../plan/10-workstream-spec.md) §4), re-checked at each
  milestone and before the core spec 1.0-candidate.
- **"Our node model moves with them" is bounded by §7.4.** Vitrin's values never
  move. When AccessKit moves, the table moves and the enums grow; an agent that
  matched `button` yesterday matches `button` tomorrow.
- **Newton is not a dependency of this page.** AccessKit's schema is what Newton
  adopts. Newton's protocols are not consumed anywhere, so their being
  unfinalized changes no value here, only the odds that the schema keeps
  moving.

## Version history

| Version | Change |
|---|---|
| 1 | no node schema |
| 2 | P2.1.1: `vitrin_view.node_role` (182 entries, AccessKit 0.25.2) and `vitrin_view.node_state` (19 derived entries, `in_transition` and `synthetic` reserved in the extension namespace); property id `0x8000` reserved for `confidence`. P2.1.2: the `canonical_v1` payload, `vitrin_view.node_property` (`name`, `description`, `value`, and `confidence` at `0x8000`) and `vitrin_view.tree_format`. P2.2.1: `node_property.source_key` (`0x8001`), the shim's opaque name for a node's source |
| 2 | P2.2.2: [the delta payload](#the-delta-payload) (`VTRD`): splice, remove, insert and patch ops in canonical order, the rules a reader applies them under, and the four resync triggers `observe_tree` makes normative; `tree_flags` `delta` defined |
| 2 | P2.2.9: [a text over 4096 bytes](#a-text-over-4096-bytes) is served whole, in `text_run` children, where the shim cut it to its first 4096 bytes and nothing said so. No value, bound or rule of the payload changed |
| 2 | P2.1.12: `node_property` `position_in_set`, `size_of_set`, `row_count` and `children_omitted` (`0x8002`): [rows that are not in the tree](#rows-that-are-not-in-the-tree). A reader that does not know them skips them |
| 2 | P2.5.7: ids from `0x80000000` up are kept for rows an app hands over without drawing them; no node of a view's tree has one. The payload is unchanged |

## License

This page and every other page under `docs/protocol/` are prose describing
`protocol/vitrin-v0.xml` (Apache-2.0) and are themselves licensed under
[CC BY 4.0](../../LICENSE-CC-BY-4.0), per decision D-005. See the repository
root [`NOTICE`](../../NOTICE) for the full license split.
