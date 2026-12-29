# Acting on a node in transition: how often the first retry lands (P2.3.4)

A node that is animating has bounds that are not final. The tree marks it
`in_transition` (`docs/protocol/12-semantic-nodes.md`), the core refuses an
act aimed at it with `stale`, and the refusal's `retry_after_epoch` names
the view epoch at which the core expects the node to settle
(`docs/protocol/04-vitrin_grant.md`, "stale"). v0 refuses and never holds
an act until the node settles. This page publishes how well that works on
the real chain: how often an agent's **first retry** after the refusal
lands, and how long a node takes from the refusal to an act that lands. The
plan sets no threshold for either number (P2.3.4's acceptance is the
measurement). The gate fails only on what the design forbids.

The numbers come from `tests/integration/test_real_in_transition.py`.

## What is measured

Shipped `vitrind`, the real C shim and the pinned Firefox ESR
(`shim/tests/firefox/firefox-esr.pin`), driven by the real Python SDK over
a real socket.

The page is `shim/tests/firefox/pages/in-transition.html`. A press on its
"Go" button slides "Mover", a 140x80 button, 660 px on a 1.2 s linear CSS
transition of `left`. A press on Go while Mover is far sends it back.

One trial:

1. The actor presses Go with `click_node`. A second grant, the watcher,
   observes until the tree marks Mover `in_transition`.
2. The actor acts on Mover with `expected_epoch` set to the version of the
   very tree that marks it. The core must refuse with `stale`, deliver
   nothing, and name a `retry_after_epoch` above `current_epoch`.
3. The watcher observes until the view's epoch reaches that epoch, **or** an
   observation shows Mover settled, whichever comes first. Then the actor
   acts once more at the version observed. That act is the **first retry**.
   If it is refused too, the actor waits again on the new answer, until an
   act lands.

The second condition in step 3 is there because a view stops drawing once
its node settles, and its epoch may then never reach the named one. The
protocol tells an agent to retry on either condition.

**Ground truth is the page's.** The page counts presses on `pointerdown`.
At the end it must count exactly one press on Mover per act the core
performed, and none anywhere else. So a refused act that was delivered
anyway fails the gate, and so does a performed act that landed off Mover.

## Results

**Measured locally, not in CI.** Measured on 2026-12-19 on the development
VPS (in a container that permits realms), Firefox ESR 140.12.0esr,
software rendering, 100 trials. CI's `integration` job runs the same test
in its own step and uploads every trial as the `epoch-transition` artifact.
Its numbers are the numbers of record, and will replace these.

| Measure | Value |
|---|---|
| Slides | 100 (none went unmarked) |
| Acts performed on a node marked in transition | **0** |
| Page's receipt | 100 presses on Go, 100 on Mover, 0 elsewhere |
| Success on first retry | **60 of 100 (60%)** |
| ... retry started by reaching `retry_after_epoch` | 12 of 52 (23%) |
| ... retry started by seeing Mover settled first | 48 of 48 (100%) |
| Refusal to an act that lands, ms (p50 / p99 / max) | 1013 / 1386 / 1570 |
| Refusal to an act that lands, epochs (p50 / p99 / max) | 47 / 65 / 73 |
| Go pressed to Mover marked, ms (p50 / p99) | 583 / 901 |
| Mover marked in transition, ms (p50 / p99) | 1014 / 1569 |
| Go pressed to an act that lands, ms (min / p50 / p99) | 1383 / 1607 / 1886 |
| Acts until one lands (p50 / max) | 1 / 33 |

Percentiles are nearest-rank.

What the numbers say:

- **Nothing was performed on a moving node.** Every act aimed at Mover while
  the tree marked it was refused, and the page saw none of them. The
  earliest act that landed came 1383 ms after Go, after the 1200 ms slide
  had ended.
- **The settle estimate is unbiased, but it is only a point estimate.**
  `retry_after_epoch` was a median 47 epochs ahead of the refusal, and the
  act that landed came a median 47 epochs after it. The estimate is the
  node's last span, and a slide's span in epochs varies with how many frames
  Firefox draws. The short slides are mostly caught first by seeing Mover
  settled (48 trials, all of which landed at once). That leaves the long
  ones to the epoch, so the retries that the epoch started succeeded only 12
  times in 52. An agent should watch for both conditions, as the protocol
  says. An agent that retries on the epoch alone, without observing, will
  mostly be refused again.
- **Marking costs about half a second.** The collector marks a node when a
  relayout sweep finds it moved. While Firefox draws, the first sweep is
  forced after 500 ms (`shim/include/a11y.h`, MOVED WITHOUT A WORD), so a
  node that started moving is unmarked for that long. An act in that window
  is judged by the node's epoch alone. Whether the node's epoch has moved by
  then is P2.3.7's false-accept question, and P2.3.7's gate measures it.
- **Settling costs about two sweeps.** The collector clears the mark after
  two sweeps in a row find the node where it was, about 100 ms apart plus
  their round trips. One still read was not enough. In an earlier run with
  a one-read rule, Firefox's software renderer stalled mid-slide long enough
  for two reads to agree, the mark cleared too early in 11 of 100 slides,
  and in one of them the act the core then performed landed off Mover. The
  page's receipt caught it. Two reads in a row is the rule that passed.
- **A read counts only if the app was free to draw before it** (since
  2026-12-29). Two reads were still not enough on an overloaded machine; the
  next section has the numbers.

## On an overloaded machine

Measured on 2026-12-29 on a laptop (Firefox ESR 140.12.0esr, software
rendering, debug `vitrind`): twelve runs at once on two CPUs, so six realms to a
CPU, of the same test with fewer trials.

| Measure | Two still reads | ... each with the app free to draw before it |
|---|---|---|
| Slides | 288 | 124 |
| Never seen marked by the watcher | 270 | 4 |
| Acts performed on Mover | 18 | 120 |
| ... of them landed off it | **17** | **0** |

The shim's log says why. Firefox steps an animation at its
`wl_surface.frame` callbacks. The core answered so late that the shim held the
callback for a quarter of a second at a time, and both reads fell inside one
hold, so Mover was "settled" at nearly every step of its slide. That stillness
was the shim's own doing. A still read now counts only if the shim answered a
callback since the sweep before it, or holds none. Two of them then have a whole
frame of the app's between them.

## What this does not cover

- **Other animations.** The page animates one node's position on a CSS
  transition. Size changes, scroll-driven motion and canvas-drawn motion are
  not measured. A scroll that the collector does not read as a move is the
  gap `docs/benchmarks/semantic-deltas.md` describes.
- **A node that starts moving between two sweeps.** It is unmarked until
  the next sweep, up to 500 ms while frames come. That window is covered by
  P2.3.7's false-accept count, not by this page.
- **Hardware rendering.** Firefox here draws with its software renderer,
  which drops frames under load. A GPU-backed renderer would draw more
  frames per slide, so a span would be more epochs.

## Reproducing

```sh
VITRIN_C_SHIM_BIN=shim/build/vitrin-shim VITRIN_IN_TRANSITION_OUT=/tmp/in-transition.json \
  PYTHONPATH=sdk/python/src python3 -m unittest discover -s tests/integration \
  -p test_real_in_transition.py -v
```

It needs a host that permits realms (`tests/integration/README.md`) and the
pinned Firefox (`bash shim/tests/firefox/fetch-esr.sh`). The test prints the
table above, without the derived rows (Go pressed to an act that lands, and
acts until one lands). Those two are computed from its JSON.
