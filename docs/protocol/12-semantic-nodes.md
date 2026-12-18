# Semantic nodes — the node schema

**Not an interface page.** This page is normative for the vocabulary of a
surface's semantic tree: what a node's role and states may be, how their values
are allocated, which external schema they are pinned to (P2.1.1), and the
**payload**: the serialization a tree travels in over an fd (P2.1.2). Its enums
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
adapter. A native path that carries a tree without AT-SPI is E2.5's
(`vitrin-semantic-v1`). "The AccessKit bridge" therefore names the schema the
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
| `in_transition` | `node_state` `0x8000` | E2.3 (P2.3.4) | the node is mid-transition (an animation, a reflow) and its geometry is not final; E2.3 specifies how node-targeted actuation answers it |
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
| `id` | `u32` | nonzero, unique within this payload; no meaning across payloads (identity across trees is E2.2's, and it is core-owned) |
| `role` | `u32` | a `node_role` value |
| `record_flags` | `u32` | bit 0: the node has bounds; every other bit MUST be zero |
| `x`, `y` | `i32` × 2 | bounds origin; both `0` when bit 0 is clear |
| `width`, `height` | `u32` × 2 | bounds size; both `0` when bit 0 is clear |
| `state_count` | `u32` | then `state_count` × `u32` `node_state` values, **strictly ascending** |
| `child_count` | `u32` | then `child_count` × `u32` child ids, **in document order** |
| `property_count` | `u32` | then that many properties in **strictly ascending id**: `id` (`u32`), `len` (`u32`), `len` bytes |

Bounds are in the surface's buffer coordinates, the space of `attach` and
`damage`, and they are served that way. P2.1.6 states how they reach the
realm view's coordinates, the space of `frame_ready` and of actuation: in
E2.1 they do not. The core stores and serves the payload without parsing it,
so it cannot translate a record it never reads, and `tree_ready` carries the
bounds exactly as the shim pushed them. The translation belongs to the first
core work that reads records, E2.2. Until then this page promises nothing
about view coordinates.

**Properties**, `node_property`:

| Property | Id | Value | AccessKit property it carries |
|---|---|---|---|
| `name` | `1` | UTF-8, at most 4096 bytes, no NUL | `label` |
| `description` | `2` | UTF-8, at most 4096 bytes, no NUL | `description` |
| `value` | `3` | UTF-8, at most 4096 bytes, no NUL | `value` |
| `confidence` | `0x8000` | 1 byte, reserved for E2.4 | none: Vitrin extension |
| `source_key` | `0x8001` | 1 to 255 opaque bytes (§ the source key) | none: Vitrin extension. AccessKit's nearest equivalent is its `NodeId`, which is the key of a tree update, not a property |

AccessKit carries far more properties than these three: text layout, table
metrics, live-region settings and more. The rest are added by appending ids
when a consumer needs one. A reader **skips** a property id it does not know,
which is what lets the set grow inside `canonical_v1`.

### The source key

`source_key` is the shim's own name for the **source node** a record was
made from: the object in the app's accessibility stack, not the record. Its
only job is to let the core tell, from one tree to the next, that two
records came from the same source node (P2.2.1). Node identity across trees
is the core's: the core assigns the ids it serves and decides what carries
an id forward. The source key is one piece of evidence for that decision.
It is not an id, and nothing on the wire names a node by it.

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
- **Optional, and unique when present.** A record may carry no key, and a
  shim that has none for any node sends none. A shim MUST NOT send the same
  key on two records of one payload. A core that receives a duplicate treats
  every record carrying it as keyless. It does not reject the payload,
  because a keyless record is still a valid record.
- **What it promises, and what it does not.** An equal key says the toolkit
  still holds the same object. It does not say the object still shows the
  same element: a toolkit that reuses an object for another element, or an
  object path for another object, makes an equal key lie. So the core
  carries an id forward on an equal key only when the role is equal too,
  and never on the key alone.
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
states and **64** properties per node. The core checks the size in E2.1 (it
does not parse the payload: the shim normalizes, the core stores and serves).
A shim that exceeds it is closed with `invalid_tree`. Readers check the rest.

**The empty tree** is the header alone, 16 bytes: `node_count` and `root` both
`0`. A view for which no tree has been stored serves it, with `tree_ready`
`version` `0`.

**Two worked examples**, which P2.1.5's and P2.1.7's golden vectors restate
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

## License

This page and every other page under `docs/protocol/` are prose describing
`protocol/vitrin-v0.xml` (Apache-2.0) and are themselves licensed under
[CC BY 4.0](../../LICENSE-CC-BY-4.0), per decision D-005. See the repository
root [`NOTICE`](../../NOTICE) for the full license split.
