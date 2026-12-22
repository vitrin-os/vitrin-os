# Epoch/CAS on an animation-heavy page: false accepts and false rejects (★P2.3.7)

PRD Doc 2 §7 says the core refuses an act whose target changed since the
agent observed it, and lets through an act whose target did not, even while
the rest of the page animates. The PRD calls that a design claim. This page
publishes the measurement of it on the real chain, against the thresholds
the plan stated before the run (`docs/plan/02-phase-2-semantic-epochs.md`,
★P2.3.7):

- **false accepts: zero** over at least 500 cycles, and one fails the gate;
- **false rejects: at most 5%**, with every refusal attributed to P2.3.1's
  invalidation classes, so that a miss says where to look.

The numbers come from `tests/integration/test_real_epoch_cas.py`, which
fails on either threshold. It is M2.4's primary gate. D-014 makes its
result a condition of freezing the epoch mechanism in the spec.

## What is measured

Shipped `vitrind`, the real C shim and the pinned Firefox ESR
(`shim/tests/firefox/firefox-esr.pin`), driven by the real Python SDK over
a real socket.

**The page** is `shim/tests/firefox/pages/epoch-cas.html`, and it never
stops drawing:

- a button that slides to and fro forever, so the collector always holds it
  in transition;
- a clock line and a progress bar, rewritten every 50 ms;
- a spinner and a pulsing panel, hidden from the tree, that only repaint.

Over the run the view's epoch moved from 44 to 12086, and most of those moves
changed no target.

**The targets** are four buttons, a text field, and the button of the first
item of a list ("Row"). Each is placed absolutely, so no other change can
move it. A seeded schedule changes one of
them, or leaves them all alone, at each press on the page's Step button.

**One cycle:**

1. The page is at rest: the targets' records have not changed for 300 ms.
2. The agent observes the tree and its epoch.
3. A second grant presses Step, and the page applies the next change.
4. A third grant observes until the core's tree shows the change.
5. The agent acts on the target it observed, with `click_node` at the epoch
   it observed.

So every change reached the core between the agent's observation and its
act. That is what the invalidation policy is asked to judge.

**The classes.** Seven change the target, and the act must be refused. Six
are PRD Doc 2 §7's invalidating ways. The seventh, `recycled`, is what a
virtual list does (GHSA-xrf2-jw24-f5hh):

| Class | The change |
|---|---|
| geometry | the target jumps 160 px down |
| role | `role="link"` on a button |
| enabled_visible | `disabled` on a button |
| text | the field's value is set from script |
| removed | the target is taken out of the page |
| reparent | the target moves into another group, at the same place on the screen |
| recycled | another row's text is drawn into the target's list item; the target itself is untouched |

Six leave the target as it is, and the act must land:

| Class | The change |
|---|---|
| none | nothing (the animations go on) |
| cosmetic | the target's colour changes |
| sibling_text | a bystander button is renamed |
| sibling_move | a bystander button moves |
| sibling_insert | a button appears in, or goes from, the target's group |
| other_row | another row's text is drawn into the list item beside the target's |

Each block of 100 cycles holds 40 invalidating ones (6, 5, 6, 5, 6, 6, 6) and
60 others (10 of each), shuffled. Every invalidating change is undone
by a separate step before the next cycle, so each cycle starts from the same
page.

**Ground truth is the page's.** It logs every press on `pointerdown`, with
the element and its generation. The generation moves on every invalidating
change and every restore. A cycle's verdict:

- **false accept:** the core performed an act on a target that had changed;
  or the page saw it land anywhere but on the target at the observed
  generation; or the page never saw it;
- **false reject:** the core refused, with `stale`, an act on a target that
  had not changed.

Every refusal is joined to its flight-recorder entry. That entry's `cause`
names why the node was stale: P2.3.1's classes, `naming`, `inserted`, `layout`,
`in_transition` or `gone`. Beside the cause, the entry holds the view's
invalidation counters.

## Results

Measured in CI on 2026-12-22 (run 51051538450, pull request #405), Firefox
ESR 140.12.0esr, software rendering. CI's `integration` job runs the test in
its own step and uploads every cycle as the `epoch-cas` artifact. These
numbers replace a local run of 2026-12-19, which had neither `recycled` nor
`other_row`.

| Class | Cycles | Performed | Refused stale | False accepts | False rejects | Causes of the refusals (flight recorder) |
|---|---|---|---|---|---|---|
| geometry (invalidating) | 30 | 0 | 30 | 0 | 0 | geometry + in_transition 30 |
| role (invalidating) | 25 | 0 | 25 | 0 | 0 | gone 25 |
| enabled_visible (invalidating) | 30 | 0 | 30 | 0 | 0 | enabled_visible 30 |
| text (invalidating) | 25 | 0 | 25 | 0 | 0 | text 25 |
| removed (invalidating) | 30 | 0 | 30 | 0 | 0 | gone 30 |
| reparent (invalidating) | 30 | 0 | 30 | 0 | 0 | gone 30 |
| recycled (invalidating) | 30 | 0 | 30 | 0 | 0 | naming 30 |
| none | 50 | 50 | 0 | 0 | 0 | - |
| cosmetic | 50 | 50 | 0 | 0 | 0 | - |
| sibling_text | 50 | 50 | 0 | 0 | 0 | - |
| sibling_move | 50 | 50 | 0 | 0 | 0 | - |
| sibling_insert | 50 | 50 | 0 | 0 | 0 | - |
| other_row | 50 | 50 | 0 | 0 | 0 | - |

| Measure | Value |
|---|---|
| Cycles | 500 |
| **False accepts** | **0** (threshold: 0) |
| **False rejects** | **0 of 300 valid acts (0%)** (threshold: 5%) |
| Correct refusals | 200 of 200 invalidating cycles |
| View epoch over the run | 44 to 12086 |
| Epochs between the agent's observation and the change in the core's tree (p50 / p99 / max) | 6 / 8 / 8 |
| A change made in the page to seen in the core's tree, ms (p50 / p99 / max) | 228 / 306 / 340 |
| PRD Doc 2 §18 steps 4-5 runs | 6, all completed, all 6 acts landed on Search |

The counters over the run, from the last stale entry's `invalidations`:
geometry 5450, role 0, enabled_visible 60, text 50, reparent 0, naming 451,
unlisted 7529, kept 544385, inserted 260, removed 168, layout 1, transitions
872, settled 869.

Percentiles are nearest-rank.

## What the numbers say

- **Both thresholds are met.** No act was performed on a changed target, and
  no act on an unchanged target was refused, though the view's epoch moved a
  median 6 times between each observation and its act. The view-level
  counter moves on every frame and every push; the per-node epochs P2.3.1
  derives from it are what keeps the sliding button, the clock and the
  progress bar from invalidating the targets.
- **The counters say why.** 7529 times a latch carried a node that had changed
  in a way no class names, against 544385 times unchanged: the clock's and the receipt's text,
  the progress bar's value, a focus moving. Their epochs did not move, and
  none of the 300 valid acts was refused. The targets and the bystander
  moved about 110 times in all, so most of the 5450 geometry invalidations
  are the sliding button's. None of them touched a target.
- **Role and reparent changes read as gone.** For both, the core's node
  identity (P2.2.1) did not carry the node into the next tree, so every one
  of those 55 acts was refused as `gone`: the stored tree no longer held the
  node the agent named. Firefox likely builds a new accessible for the
  element in both cases. This run does not show which, only that identity
  did not match it. The refusal is right, and so is the agent's next step,
  which is to observe again. But P2.3.1's own `role` and `reparent` counters
  read 0 over the whole run. On this browser they were never what refused
  an act.
- **A recycled row is refused by its text alone.** All 30 `recycled` acts
  were refused for `naming`: the button kept its id, its record and its place,
  and only the text beside it changed. Before that class existed the core
  performed such an act (GHSA-xrf2-jw24-f5hh). Redrawing the row beside the
  target's refused none of 50.
- **A target that jumps is refused twice over.** Every geometry refusal also
  carried `in_transition`, with a `retry_after_epoch`: the collector marks a
  node that moved until two sweeps in a row find it still
  (`docs/benchmarks/epoch-transition.md`).
- **The gate found a collector defect on its first run.** A button disabled
  from script never read disabled in the core's tree, because Firefox
  signals only one of the two states the normalizer reads disabled from.
  Before that fix, an act on a button that had been disabled at run time
  would have been performed. The collector now re-reads a node's states when
  either state of the pair changes (`shim/include/a11y.h`, WHAT NO SIGNAL
  CARRIES). The run above is after the fix.

## What this does not cover

- **A change the collector has not reported yet.** The core can refuse only
  on what it was told. A target that moved in the page but not yet in the
  tree is judged by its old record. The collector re-reads bounds after the
  app stops drawing, and at most 500 ms after it started
  (`shim/include/a11y.h`, MOVED WITHOUT A WORD). An act in that window is
  outside the policy this page measures. The window is the collector's, and
  it is published there. Here, a change reached the core's tree a median
  228 ms after the page made it, and at most 340 ms.
- **Other toolkits.** In Firefox a role change or a reparent reads as a
  node gone (above). A toolkit whose node identity survives either change
  would exercise P2.3.1's own `role` and `reparent` classes, which no run
  here has.
- **`type_into`.** Every act here is `click_node`. `type_into` shares the
  comparison, and adds that its node must be the one focused node.
- **The PRD file's except branch on the real chain.** Steps 4 and 5 observe
  and act back to back, so their act was never stale here.
  `sdk/python/tests/test_prd_18.py` runs the except branch against the mock
  core.

## Reproducing

```sh
VITRIN_C_SHIM_BIN=shim/build/vitrin-shim VITRIN_EPOCH_CAS_OUT=/tmp/epoch-cas.json \
  PYTHONPATH=sdk/python/src python3 -m unittest discover -s tests/integration \
  -p test_real_epoch_cas.py -v
```

It needs a host that permits realms (`tests/integration/README.md`) and the
pinned Firefox (`bash shim/tests/firefox/fetch-esr.sh`). The test prints the
tables above and every cycle as JSON.
