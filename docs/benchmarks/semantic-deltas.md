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

Measured in CI on 2026-12-22 UTC (GitHub Actions run 51051538450, pull
request #405, commit 296109e), Firefox ESR 140.12.0esr, with the collector
re-reading every node's bounds after the app draws (P2.2.8's fix,
`shim/include/a11y.h`, MOVED WITHOUT A WORD). All numbers are bytes.
Percentiles are nearest-rank. "Full/delta, totals" divides the summed
full-tree bytes by the summed delta bytes. "Full-tree replies" counts steps
on which the core sent a full tree instead of a delta (none did).

| Part | Steps | Delta p50 | Delta p90 | Delta max | Full tree p50 | Full tree p90 | Full tree max | Full/delta, totals | Full/delta, medians | Full-tree replies |
|---|---|---|---|---|---|---|---|---|---|---|
| **Session** | 144 | **579** | 2728 | 24783 | 8938 | 67383 | 77899 | 8.0x | 15.4x | 0 |
| Identity corpus | 128 | 547 | 2151 | 2728 | 8862 | 9922 | 10443 | 11.9x | 16.2x | 0 |
| corpus: text | 44 | 139 | 813 | 1660 | 8634 | 9439 | 9453 | 26.7x | 62.1x | 0 |
| corpus: sibling | 43 | 433 | 1007 | 1861 | 8806 | 9620 | 10099 | 16.2x | 20.3x | 0 |
| corpus: rerender | 41 | 1202 | 2191 | 2728 | 8985 | 9926 | 10443 | 6.4x | 7.5x | 0 |
| **Article page** | 16 | **7846** | 20597 | 24783 | 73561 | 73625 | 77899 | 6.1x | 9.4x | 0 |
| article: more | 2 | 7826 | 7846 | 7846 | 67102 | 73486 | 73486 | 9.0x | 8.6x | 0 |
| article: filter | 3 | 18739 | 24783 | 24783 | 67385 | 73495 | 73495 | 4.7x | 3.6x | 0 |
| article: sort | 3 | 17350 | 17373 | 17373 | 73506 | 73561 | 73561 | 4.2x | 4.2x | 0 |
| article: refs | 2 | 1286 | 5714 | 5714 | 73575 | 77899 | 77899 | 21.6x | 57.2x | 0 |
| article: page | 3 | 3389 | 3421 | 3421 | 73621 | 73621 | 73621 | 21.7x | 21.7x | 0 |
| article: scroll | 3 | 20597 | 20597 | 20597 | 73625 | 73625 | 73625 | 3.6x | 3.6x | 0 |

**The threshold is met, and for the article page only just.** The
session's median delta is 579 bytes. The article page's alone is 7846
bytes, 346 bytes under 8 KB. At the median an agent receives 15 times fewer
bytes than a full tree would cost, and 8 times fewer over the whole
session.

**These numbers replace a first measurement that was wrong in the
threshold's favour.** The first run of this session (run 50354920563, pull
request #380) measured the article page's median at 3389 bytes and every
scroll at 73 bytes. Its tree kept each node's bounds from before the step:
Firefox sends no bounds-changed when a page scrolls or reflows, and the
collector did not read them again. P2.2.8's gate found that through
presses that landed on the wrong element. With bounds that follow the
page, every step that moves content moves every node below it, and the
delta carries each moved node's new bounds.

What the distribution says:

- **A step that moves content now costs in proportion to what it moves.**
  A scroll is 20.6 KB, 28% of the full tree, because every node's bounds
  are absolute (its place in the surface) and a scroll changes them all.
  Filtering the contents removes entries near the top and moves every node
  below them: 18.7 KB at the median, against 590 bytes when the bounds were
  stale. In the corpus, a sibling inserted or removed moves its later
  siblings: 433 bytes at the median, against 242.
- **Re-renders cost the most in the corpus, as P2.2.2 expected.** A full
  single-page-app re-render (`corpus: rerender`) has a median of 1.20 KB,
  against 139 bytes for an in-place text update. P2.2.1's identity carries
  no node the page rebuilt (GHSA-xrf2-jw24-f5hh; until then it carried some
  of them, and the median was 1.19 KB). Each node it cannot carry is
  removed and inserted again, and an insert carries the whole record.
- **The table sorts cost 17.4 KB**, 13.3 KB before that change. Sorting
  rebuilds the rows, so every row is removed and inserted. This is the delta size the plan's risk R2.2 describes for a
  structural change, and the hybrid format (P2.2.2) keeps it to that table
  rather than the whole tree.
- **The article page's margin is thin, and on a slower host it was gone.**
  The same session, run on a development host in the CI recipe's image
  (2026-12-19, the same binaries), measured the article page's median at
  13.3 KB and failed: the core answered three of its steps, two scrolls and
  a comment load, with a full tree instead of a delta. Why it did there and
  not in CI was not measured. CI is the number this page publishes; the
  local run says the article page's half of the gate is not robust.

## What this does not cover

- **Cross-document navigation.** A new page replaces the whole tree. How
  the core serves that is decided by P2.2.2's resync rules, not by the size
  of a delta, and this session has no navigation.
- **Pages much larger than the article page.** A long feed or a large
  spreadsheet has thousands of nodes, and a scroll moves every node's
  bounds, so it costs in proportion: on the article page it is already 28%
  of the full tree. Bounds relative to a scrolling ancestor would make a
  scroll one node's change. That is a protocol change no plan item owns
  yet.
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
