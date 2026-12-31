<!-- SPDX-License-Identifier: MPL-2.0 -->
# The node-identity corpus (P2.2.1)

These are the trees P2.2.1's acceptance is measured against:
`crates/vitrin-core/src/semantic/identity.rs` replays them offline through
the core's node identity and judges every id it carries against ground
truth. The test is `semantic::identity::corpus` (run it with `cargo test -p
vitrin-core --bin vitrind semantic::identity::corpus -- --nocapture` to print
the table below).

## What is here

`CLASS/TRACE/NN.vtree`: one directory per mutation class, one per trace,
and the trace's trees in step order. Step `00` is the trace's first render.
Every later step is one mutation of the class's kind:

| Class | Mutation | Traces |
|---|---|---|
| `text` | in-place text updates: the same DOM nodes, new text, values or labels | counter, form values, todo item edits, a price table, a progress bar, breadcrumb labels, an article, check box labels |
| `sibling` | sibling inserts and removals: every node not inserted or removed stays the same DOM node | todo add/remove, table rows, a toast stack, a conditional form field, a chat log, a toolbar, tabs, an accordion |
| `rerender` | full single-page-app re-renders: `#app.innerHTML` replaced on every step, so no DOM node inside it survives one | counter, an identical re-render, todo toggles, todo add/remove, a todo list with duplicate items, a table sort, form validation messages, pricing cards replaced by others |

That makes 24 traces and 128 trees. Each tree is a `canonical_v1` payload,
byte for byte what the shim would have pushed to the core at that step,
with `source_key` included.

## How it was recorded

From **real Firefox ESR 140.12.0esr** (`shim/tests/firefox/firefox-esr.pin`)
running as the real shim's app, showing
`shim/tests/firefox/pages/identity-corpus.html#CLASS`. The page plays the
class's traces, one step every 3 s.
`shim/tests/identity_record.py` keeps the collector's own mirror dump
(`--a11y-mirror`) as it stood at the end of each step, before the next one's
change began (below). It normalizes each
dump through the shim's normalizer (`a11y-normalize`, the code the shim
runs at a push). It records the **mirror**, not a fresh walk, because the
corpus pins what the core receives. The
recording was run inside the shim's dev image, with the Firefox from
`shim/tests/firefox/fetch-esr.sh` mounted at `/ff`:

```
python3 -I shim/tests/identity_record.py shim/build/vitrin-shim \
    shim/build/a11y-normalize /ff/firefox/firefox OUT CLASS
```

## Ground truth

Every element the page makes carries `aria-description="t:LABEL"`, which
names the logical element (a todo item, its delete button). The label
stays the same when a re-render rebuilds the element, and it is unique
within one tree. Firefox reports it as the node's `description`. The test
**strips every description before identity sees a tree**, and the
fingerprint reads no description in any case. The answer is never part of
the evidence.

For each pair of consecutive trees in a trace:

- a **false identification** is a node whose id was carried from an old
  node that had a different label, or that had a label on one side only;
- an **opportunity** is a label present once in both trees. It is
  **re-identified** when the new node holds the old node's id.

Nodes with no label on either side (Firefox's own chrome) are carried and
not judged.

## Results, and the tier table

The acceptance is zero false identifications over the whole corpus. The
test asserts it, and it pins the numbers below, so a change to identity
that moves one has to move this table too.

| Class | Traces | Tree pairs | Opportunities | Carried by source key | Carried by fingerprint | Re-identified | False identifications |
|---|---|---|---|---|---|---|---|
| `text` | 8 | 36 | 285 | 285 | 0 | 285 (100%) | **0** |
| `sibling` | 8 | 35 | 270 | 270 | 0 | 270 (100%) | **0** |
| `rerender` | 8 | 33 | 332 | 33 | 0 | 33 (9.9%) | **0** |

`rerender` read 60.4% until GHSA-xrf2-jw24-f5hh, on the recording before this
one (below). Tier 2 then also bound nodes whose source keys differed, 129 of
them there, all rightly; on a page outside
this corpus it bound the Delete button of one dialog to the next dialog's.
Without the page's own source keys (the test removes them from every labelled
node but `#app`), tier 2 carries 118 of the 332, so 45.5% are re-identified,
with zero false identifications. That is what a source that sends no keys
gets.

What each tier holds, what it costs, and where it degrades:

| Tier | Carries an id when | Measured | Degrades to invalidation when | What it cannot see |
|---|---|---|---|---|
| 1. source key | `source_key` is in both trees, once in each, and the role is equal | all of `text` and `sibling`. In `rerender` it carries only `#app`, the one element the page does not rebuild | the toolkit makes a new object for the element: every node a re-render rebuilds | an object the toolkit or the page reuses for another logical element of the same role. A framework that patches a list item by index instead of by key keeps the DOM node, so the key carries the id to the other item, and only the node's epoch moves (`semantic/naming.rs`). The corpus has no such trace: Firefox sends no signal when a description changes, so the ground truth cannot follow a relabelled node |
| 2. fingerprint | the two nodes' source keys do not differ, and the node's content (role, name, value, and its children's content, to the leaves) and every ancestor's content up to the nearest tier-1 anchor are unchanged and occur once in each tree, and the node is no twin (unique in its own tree without anchors) | nothing here, since Firefox's every node has a key; 118 of `rerender`'s 332 opportunities with the page's keys removed | the node's text, name or value changed. A parent gained, lost or reordered a child, so the parent and everything below it is invalidated (todo add/remove, form validation, table sort). Two identical siblings are twins and stay ambiguous (the duplicate todo items) | an element replaced, in the same place, by another that agrees in every field the fingerprint reads. Nothing in the tree tells them apart |
| 3. invalidation | nothing resolves | the other 299 `rerender` opportunities | always explicit: the old id is reported as invalidated and never reused | — |

**The first recording looked as if the collector lost nodes. It did not.**
Until 2026-12-31 some trees here lacked a node the page still had: row Cid was
missing from `sibling/table-rows` step 03, one step before the page removes it.
The recorder had kept the last dump that carried a step's marker. Firefox
announces a step's removals before the marker's new text, so that dump could
be the start of the next step. The recorder now takes the dump from before the
next step began, and says when the two differ: in 7 of the 128 steps of this
recording. Every tree here has every labelled node of its step. In 80 more
steps, the mirror two seconds into the step was compared with a fresh walk of
`#app`, and none differed. The core can still be sent such a half-changed tree
for a moment, between two of Firefox's signals.

**The corpus caught a design error.** Before the no-twin rule, tier 2
anchored at key-carried ancestors and counted uniqueness only on the
anchored fingerprint. In the first recording's `sibling/table-rows` step 03,
which held such a half-changed tree, that produced two
false identifications. The rows differ only in their cells' values, so
they are twins. The rows that survived by key set their cells apart, and
the cells of the row already gone looked unique by elimination: they
bound to the cells of row Eve, appended in the same step. The rule that
fixes it is in `identity.rs`, and the case is a unit test there
(`anchors_never_make_a_twin_look_unique`).
