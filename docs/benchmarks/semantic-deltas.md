# Semantic tree deltas: how many bytes an agent receives per step (P2.2.7)

The PRD's claim for the semantic layer is "KB-scale deltas, not MB
screenshots" (PRD Doc 2 §6.2). This page publishes the measurement of that
claim on the real chain, and the plan's threshold for it: **the median delta
must be at most 8 KB** (`docs/plan/02-phase-2-semantic-epochs.md`, ★P2.2.7).
The numbers are produced by `tests/integration/test_real_semantic_delta_size.py`,
which fails if the median is over the threshold. The threshold is not moved
after a number is seen (plan R2.2).

## What is measured

Shipped `vitrind`, the real C shim and the pinned Firefox ESR
(`shim/tests/firefox/firefox-esr.pin`), driven by the real Python SDK over a
real socket, in CI's `integration` job (step "Delta size, ★P2.2.7").

One number per step of a scripted session: the size in bytes of the
`observe_tree` reply an agent receives when it observes again after the step
has finished. That is the payload the core served, as `tree_ready` states its
`size`, and normally a delta against the tree the agent held (P2.2.4).

How a step is cut matters, because a faster observer would see smaller
deltas. A driver grant acts, then observes until the page's marker names the
step and the tree has not changed for one second. Only then does a second,
measured grant observe. So each measured delta covers one whole step, the way
an agent that observes, acts and observes again receives it.

Beside each delta is the **full-tree baseline**: the canonical encoding of
the same tree at the same version, which is what a full `observe_tree` would
have carried. On each grant's first reply, which is a full tree, the test
checks that this encoding's length equals the size the core served.

## The session

Two checked-in pages under `shim/tests/firefox/pages/`, opened as `file://`
from a read-only bind. The plan names a local static server, but a server on
the host is not reachable from inside a realm (its network namespace has only
`lo`), and a bound file is just as pinned.

1. **The identity corpus** (`identity-corpus.html?driven#all`): P2.2.1's 24
   traces of the three mutation classes, 128 steps, one per press on the
   page's "Next step" button. The classes are in-place text updates, sibling
   inserts and removals, and full single-page-app re-renders. The pages are
   small: a whole tree, Firefox's window chrome included, is about 7.5 KB.
2. **An article-sized page** (`browse-article.html`, generated from a fixed
   seed): 458 nodes, a 60.7 KB full tree. 16 steps: loading more comments
   (twice), filtering the contents by typing (two letters, then clearing),
   sorting a table (three times), opening and closing a disclosure, paging a
   directory (three times), and scrolling (down twice, up once).

The corpus alone could not fail the threshold, since even its full trees are
under 8 KB. The article page is there so the threshold can fail, and the test
checks the median of each page on its own as well as of the whole session.

## Results

Measured in CI on 2026-12-18 (GitHub Actions run 50354920563, pull request
#380), Firefox ESR 140.12.0esr. All numbers are bytes. Percentiles are
nearest-rank. "Full/delta, totals" divides the summed full-tree bytes by the
summed delta bytes. "Full-tree replies" counts steps on which the core sent
a full tree instead of a delta (none did).

| Part | Steps | Delta p50 | Delta p90 | Delta max | Full tree p50 | Full tree p90 | Full tree max | Full/delta, totals | Full/delta, medians | Full-tree replies |
|---|---|---|---|---|---|---|---|---|---|---|
| **Session** | 144 | **354** | 2092 | 13327 | 8938 | 67383 | 77899 | 15.2x | 25.2x | 0 |
| Identity corpus | 128 | 354 | 1555 | 2629 | 8862 | 9922 | 10443 | 15.0x | 25.0x | 0 |
| corpus: text | 44 | 133 | 769 | 1616 | 8634 | 9439 | 9453 | 29.3x | 64.9x | 0 |
| corpus: sibling | 43 | 242 | 624 | 1817 | 8806 | 9620 | 10099 | 24.2x | 36.4x | 0 |
| corpus: rerender | 41 | 1150 | 2092 | 2629 | 8985 | 9926 | 10443 | 7.9x | 7.8x | 0 |
| **Article page** | 16 | **3389** | 13266 | 13327 | 73561 | 73625 | 77899 | 15.3x | 21.7x | 0 |
| article: more | 2 | 6638 | 6658 | 6658 | 67102 | 73486 | 73486 | 10.6x | 10.1x | 0 |
| article: filter | 3 | 590 | 6634 | 6634 | 67385 | 73495 | 73495 | 27.9x | 114.2x | 0 |
| article: sort | 3 | 13266 | 13327 | 13327 | 73506 | 73561 | 73561 | 5.5x | 5.5x | 0 |
| article: refs | 2 | 186 | 4614 | 4614 | 73575 | 77899 | 77899 | 31.6x | 395.6x | 0 |
| article: page | 3 | 3389 | 3421 | 3421 | 73621 | 73621 | 73621 | 21.7x | 21.7x | 0 |
| article: scroll | 3 | 73 | 73 | 73 | 73625 | 73625 | 73625 | 1008.6x | 1008.6x | 0 |

**The threshold is met by the chain as it serves trees today, and that is a
lower bound.** The session's median delta is 354 bytes, and the article
page's alone is 3.4 KB, both under 8 KB. At the median an agent receives 25
times fewer bytes than a full tree would cost, and about 15 times fewer over
the whole session. But the chain does not yet report every change of
geometry (the last item below), and a delta that carried every moved node's
bounds would be larger. These numbers have to be measured again once the
collector reports moved bounds.

What the distribution says:

- **Re-renders cost the most, as P2.2.2 expected.** A full single-page-app
  re-render (`corpus: rerender`) has a median of 1.15 KB, against 133 bytes
  for an in-place text update. P2.2.1's identity carries only some of the
  rebuilt nodes (60% in its offline corpus). Each node it cannot carry is
  removed and inserted again, and an insert carries the whole record.
- **The largest deltas are the article page's table sorts, at 13.3 KB**,
  above the threshold. Sorting reorders a parent's children, so tier 2
  cannot carry the rows, and every row is removed and inserted. The delta
  is 18% of the full tree's size. This is the delta size the plan's risk
  R2.2 describes for a structural change, and the hybrid format (P2.2.2)
  keeps it to that table rather than the whole tree.
- **Moved geometry is missing from the trees, so these deltas undercount
  it.** A scroll's delta was 73 bytes: the page's own marker text and
  nothing else, and no node's bounds moved in the tree after the page
  scrolled. The same gap appears without scrolling. ★P2.2.8
  (`test_real_node_stability.py`, same corpus, same chain) pressed held
  nodes at their bounds after each step, and 21 of 96 presses landed on
  another element. Each one followed a layout shift: a sibling inserted or
  removed above the node, or a neighbour's text grown. The tree still held
  the node's old bounds. The likeliest cause, not yet confirmed from the
  collector's own mirror dump, is that bounds are re-read only for a node
  that signals a change, and a node that a layout shift moves sends no
  signal. The scroll rows are kept because the test measures
  what the chain serves, but they say nothing about what a correct scroll
  would cost, and neither do the other steps' missing bounds patches.

## What this does not cover

- **Cross-document navigation.** A new page replaces the whole tree. How
  the core serves that is decided by P2.2.2's resync rules, not by the size
  of a delta, and this session has no navigation.
- **Pages much larger than the article page.** A long feed or a large
  spreadsheet has thousands of nodes. A change that touches most of them,
  such as a scroll that moves every node's bounds, costs in proportion.
- **Tokens and task success.** This page compares a delta with a full tree.
  The comparison with the screenshot baseline, on tokens, success rate and
  wall-clock time, is P2.9.1's benchmark, and neither substitutes for the
  other.

## Reproducing

```sh
VITRIN_C_SHIM_BIN=shim/build/vitrin-shim VITRIN_DELTA_SIZE_OUT=/tmp/deltas.json \
  PYTHONPATH=sdk/python/src python3 -m unittest discover -s tests/integration \
  -p test_real_semantic_delta_size.py -v
```

It needs a host that permits realms (`tests/integration/README.md`) and the
pinned Firefox (`bash shim/tests/firefox/fetch-esr.sh`). The test prints the
table above and every step as JSON. CI uploads the JSON as the
`semantic-deltas` artifact.
