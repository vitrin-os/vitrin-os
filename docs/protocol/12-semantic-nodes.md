# Semantic nodes — the node schema

**Not an interface page.** This page is normative for the vocabulary of a
surface's semantic tree: what a node's role and states may be, how their values
are allocated, and which external schema they are pinned to. Its two enums live
on [`vitrin_view`](./06-vitrin_view.md) (`node_role`, `node_state`). The tree
**payload** (the serialization carried over an fd) and the messages that carry
it are P2.1.2's and are specified on the interface pages that own them.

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

One rule for every enum of the node schema: `node_role`, `node_state`, and the
node property ids that P2.1.2's payload defines.

| Values | Meaning |
|---|---|
| `0` – `0x7fff` | **AccessKit-derived.** Every value here is the target of at least one line of the mapping table. A later pin appends here. |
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

`confidence` is a property, not a state, and the property-id table is P2.1.2's.
**The id `0x8000` is reserved for it here.** P2.1.2 MUST allocate it at that
value, and no other property may take it.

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
| 2 | `vitrin_view.node_role` (182 entries, AccessKit 0.25.2) and `vitrin_view.node_state` (19 derived entries, `in_transition` and `synthetic` reserved in the extension namespace); property id `0x8000` reserved for `confidence` |

## License

This page and every other page under `docs/protocol/` are prose describing
`protocol/vitrin-v0.xml` (Apache-2.0) and are themselves licensed under
[CC BY 4.0](../../LICENSE-CC-BY-4.0), per decision D-005. See the repository
root [`NOTICE`](../../NOTICE) for the full license split.
