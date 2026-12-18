# SPDX-License-Identifier: Apache-2.0
"""P2.3.4: an animating node is refused with a retry epoch, and lands after it.

Shipped `vitrind` + the real C shim + the pinned Firefox ESR on a checked-in
CSS-transition page (`shim/tests/firefox/pages/in-transition.html`), driven
by the real Python SDK over a real socket. One press on the page's "Go"
button slides "Mover" 660 px on a 1.2 s linear transition of its `left`.

# One trial

1. The actor presses Go with `click_node` (Go never moves) and a watcher
   grant observes until the tree marks Mover `in_transition`: the collector's
   relayout sweep saw it move while Firefox drew (shim/include/a11y.h, IN
   TRANSITION).
2. The actor acts on Mover with `expected_epoch` the version of the very
   tree that marks it. The core must refuse: `stale`, nothing delivered, and
   a `retry_after_epoch` above `current_epoch` naming when it expects Mover
   to settle.
3. The watcher observes until the view's epoch has reached that epoch, or
   an observation shows Mover settled, whichever comes first, and the actor
   acts once more at the version observed: the **first retry**. If it is
   stale too, it waits again on the new answer, until the act lands.

A slide the collector never marks (it is shorter than a forced sweep can
catch) is counted and does not make a trial; the gate needs TRIALS marked
ones.

# Ground truth is the page's

The page counts presses on `pointerdown` in its receipt line. At the end it
must count exactly one press on Mover per act the core performed, and none
anywhere else: a refused act that was delivered, or a performed one that
landed off Mover, breaks the count. The core cannot agree with itself here.

# What is published

The success-on-first-retry rate (overall, and split by what started the
retry: the epoch reached, or the node seen settled first), and the
settle-latency distribution: the refusal to the act landing, in ms and in
epochs, and how long Mover stayed marked. Printed as the table
`docs/benchmarks/epoch-transition.md` publishes; with
`VITRIN_IN_TRANSITION_OUT`, every trial is written as JSON. The rate is
reported, not gated: P2.3.4's acceptance is the measurement, and the gate
fails on what the design forbids (an act performed on a marked node, a
refusal without a retry epoch, a press the page saw that the core did not
perform).

Needs the pinned Firefox, so it skips in `run.sh` with
`VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step,
bounded to `Ran N` >= 1.
"""

from __future__ import annotations

import json
import os
import time
import unittest

from firefox_realm import PAGES, FirefoxRealm, text_of
from harness import require_binaries, whole_realm_grant

require_binaries()

from vitrin_os import NodeState, StaleEpoch, click, errors  # noqa: E402

PAGE = PAGES / "in-transition.html"

#: Marked slides the gate needs (the plan's ">= 100 trials").
TRIALS = 100
#: Slides, marked or not, before the gate gives up on reaching TRIALS.
MAX_SLIDES = 160
#: A slide lasts 1.2 s; one not marked by then went unmarked.
MARK_WAIT_S = 2.5
#: From the refusal to the act landing, at most.
LAND_WAIT_S = 10.0
#: How often the watcher observes while it waits.
POLL_S = 0.01
#: The tree has stopped changing for this long: the page is at rest.
QUIET_S = 0.3

IN_TRANSITION = int(NodeState.IN_TRANSITION)


def receipt(tree) -> dict[str, int] | None:
    r = text_of(tree, "receipt:")
    if r is None:
        return None
    return {k: int(v) for k, v in (kv.split("=") for kv in r[len("receipt:"):].split())}


def moving(tree, node_id: int) -> bool | None:
    """Whether node `node_id` is marked in transition; None when it is gone."""
    node = tree.nodes.get(node_id)
    if node is None:
        return None
    return IN_TRANSITION in (int(s) for s in node.states)


def pct(xs: list[float], p: float) -> float:
    """The nearest-rank percentile `p` (0..100) of `xs`."""
    s = sorted(xs)
    k = max(0, min(len(s) - 1, -(-len(s) * p // 100) - 1))
    return s[int(k)]


class RealInTransition(FirefoxRealm):
    #: 100 trials of about 2 s each, plus Firefox's boot.
    ALARM_S = 900

    def act(self, actor, node_id: int, expected_epoch: int) -> StaleEpoch | None:
        """One act; the StaleEpoch it was answered with, None when performed.

        A rate-limited act was not performed and is sent again after the
        hint: that is the bucket's answer, not the compare-and-swap's.
        """
        while True:
            try:
                actor.actuate(click(node_id), expected_epoch=expected_epoch)
                return None
            except StaleEpoch as stale:
                return stale
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.02))

    def test_an_animating_node_is_refused_with_a_retry_epoch_and_lands_after_it(self):
        core = self.boot(PAGE)
        spine = self.spine(core)
        self.assertEqual(spine[0], "vitrind")
        self.assertTrue(spine[2].startswith("firefox"))
        conn = core.connect()
        watcher = whole_realm_grant(conn)
        actor = whole_realm_grant(conn)

        def booted(tree):
            go, mover = tree.find("button", "Go"), tree.find("button", "Mover")
            return (
                receipt(tree) is not None
                and go is not None and go.bounds is not None
                and mover is not None and mover.bounds is not None
            )

        obs = self.settle(watcher, booted, 1.0, 120.0, "the transition page's first tree")
        go_id = obs.tree.find("button", "Go").id
        mover_id = obs.tree.find("button", "Mover").id

        trials: list[dict] = []
        slides = unmarked = performed_on_mover = go_stale = 0
        accepted_marked: list[int] = []
        no_retry_epoch: list[str] = []
        while len(trials) < TRIALS and slides < MAX_SLIDES:
            rest = self.settle(
                watcher,
                lambda t: moving(t, mover_id) is False and t.nodes.get(go_id) is not None,
                QUIET_S,
                30.0,
                f"Mover at rest before slide {slides + 1}",
            )
            # Go never moves, so its act lands; a stale one (another
            # change Go's epoch moved for) is observed again and repeated.
            version = rest.version
            while (stale := self.act(actor, go_id, version)) is not None:
                go_stale += 1
                version = self.observe(watcher, time.monotonic() + 10).version
            slides += 1
            t_go = time.monotonic()

            marked = None
            while time.monotonic() < t_go + MARK_WAIT_S:
                o = self.observe(watcher, t_go + MARK_WAIT_S + 10)
                if moving(o.tree, mover_id):
                    marked = o
                    break
                time.sleep(POLL_S)
            if marked is None:
                unmarked += 1
                continue
            t_marked = time.monotonic()

            # The act at the version of the very tree that marks Mover.
            first = self.act(actor, mover_id, marked.version)
            t_refused = time.monotonic()
            if first is None:
                performed_on_mover += 1
                accepted_marked.append(marked.version)
                continue
            if first.retry_after_epoch == 0:
                # Stale for another reason: Mover settled between the
                # observation and the act. Not a transition answer.
                no_retry_epoch.append(
                    f"slide {slides}: stale at {first.current_epoch} with retry 0 "
                    f"(observed marked at {marked.version})"
                )
            elif first.retry_after_epoch <= first.current_epoch:
                no_retry_epoch.append(
                    f"slide {slides}: retry_after_epoch {first.retry_after_epoch} is not above "
                    f"current_epoch {first.current_epoch}"
                )

            # Wait for the named epoch, or for Mover seen settled; then retry.
            retry_at = first.retry_after_epoch
            answers = [first]
            attempts, first_ok, first_trigger = 0, None, None
            cleared_ms = None
            deadline = t_refused + LAND_WAIT_S
            landed = None
            while landed is None:
                o = self.observe(watcher, deadline + 10)
                state = moving(o.tree, mover_id)
                self.assertIsNotNone(state, "Mover left the tree mid-slide")
                if state is False and cleared_ms is None:
                    cleared_ms = (time.monotonic() - t_marked) * 1000.0
                reached = o.version >= retry_at
                if reached or state is False:
                    attempts += 1
                    answer = self.act(actor, mover_id, o.version)
                    if attempts == 1:
                        first_ok = answer is None
                        first_trigger = "epoch" if reached else "settled"
                    if answer is None:
                        landed = (time.monotonic(), o.version)
                        performed_on_mover += 1
                        break
                    answers.append(answer)
                    retry_at = answer.retry_after_epoch
                if time.monotonic() > deadline:
                    self.fail(f"slide {slides}: Mover's act did not land within "
                              f"{LAND_WAIT_S:.0f}s of the refusal ({attempts} retries; "
                              f"answers {[(a.current_epoch, a.retry_after_epoch) for a in answers]})")
                time.sleep(POLL_S)
            trials.append({
                "slide": slides,
                "marked_after_ms": round((t_marked - t_go) * 1000.0, 1),
                "marked_version": marked.version,
                "refused_current_epoch": first.current_epoch,
                "retry_after_epoch": first.retry_after_epoch,
                "first_retry_ok": first_ok,
                "first_retry_trigger": first_trigger,
                "retries": attempts,
                "refused_to_landed_ms": round((landed[0] - t_refused) * 1000.0, 1),
                "refused_to_landed_epochs": landed[1] - first.current_epoch,
                "marked_for_ms": None if cleared_ms is None else round(cleared_ms, 1),
            })

        # The page's own count: one press on Mover per act performed, none
        # elsewhere, one on Go per slide.
        deadline = time.monotonic() + 15.0
        while True:
            r = receipt(self.observe(watcher, deadline).tree)
            if r is not None and r["mover"] >= performed_on_mover and r["go"] >= slides:
                break
            if time.monotonic() > deadline:
                break
            time.sleep(0.1)

        n = len(trials)
        first_ok = sum(1 for t in trials if t["first_retry_ok"])
        by_epoch = [t for t in trials if t["first_retry_trigger"] == "epoch"]
        by_settle = [t for t in trials if t["first_retry_trigger"] == "settled"]
        lat_ms = [t["refused_to_landed_ms"] for t in trials]
        lat_ep = [t["refused_to_landed_epochs"] for t in trials]
        marked_for = [t["marked_for_ms"] for t in trials if t["marked_for_ms"] is not None]
        mark_lag = [t["marked_after_ms"] for t in trials]
        rate = lambda ts: (100.0 * sum(1 for t in ts if t["first_retry_ok"]) / len(ts)) if ts else 0.0  # noqa: E731
        print("", flush=True)
        print("| Measure | Value |")
        print("|---|---|")
        print(f"| Slides | {slides} ({unmarked} never marked in transition) |")
        print(f"| Trials (marked slides) | {n} |")
        print(f"| Success on first retry | {first_ok} of {n} ({rate(trials):.1f}%) |")
        print(f"| ... retry started by reaching retry_after_epoch | "
              f"{sum(1 for t in by_epoch if t['first_retry_ok'])} of {len(by_epoch)} "
              f"({rate(by_epoch):.1f}%) |")
        print(f"| ... retry started by seeing the node settled first | "
              f"{sum(1 for t in by_settle if t['first_retry_ok'])} of {len(by_settle)} "
              f"({rate(by_settle):.1f}%) |")
        if n:
            print(f"| Refusal to landed, ms (p50 / p99 / max) | {pct(lat_ms, 50):.0f} / "
                  f"{pct(lat_ms, 99):.0f} / {max(lat_ms):.0f} |")
            print(f"| Refusal to landed, epochs (p50 / p99 / max) | {pct(lat_ep, 50):.0f} / "
                  f"{pct(lat_ep, 99):.0f} / {max(lat_ep):.0f} |")
            print(f"| Go to marked, ms (p50 / p99) | {pct(mark_lag, 50):.0f} / "
                  f"{pct(mark_lag, 99):.0f} |")
        if marked_for:
            print(f"| Marked in transition, ms (p50 / p99) | {pct(marked_for, 50):.0f} / "
                  f"{pct(marked_for, 99):.0f} |")
        print(f"| Page's receipt | {r} |")
        print(f"| Acts performed on Mover | {performed_on_mover} |")
        print(f"[in-transition] performed on a marked node: {len(accepted_marked)}", flush=True)
        out = os.environ.get("VITRIN_IN_TRANSITION_OUT")
        if out:
            with open(out, "w") as f:
                json.dump({"slides": slides, "unmarked": unmarked, "go_stale": go_stale,
                           "receipt": r, "performed_on_mover": performed_on_mover,
                           "trials": trials}, f, indent=1)

        self.assertEqual(accepted_marked, [], "the core performed an act on a node whose "
                         "observed tree marked it in transition")
        self.assertEqual(no_retry_epoch, [], "a refusal of a marked node did not name an "
                         "epoch above the one it was judged at")
        self.assertGreaterEqual(n, TRIALS, f"only {n} of {slides} slides were marked in "
                                "transition: the collector misses the motion")
        self.assertIsNotNone(r, "the page's receipt line is gone")
        self.assertEqual(r["miss"], 0, "a performed act landed off both buttons")
        self.assertEqual(r["go"], slides, "the page counted another number of presses on Go "
                         "than the acts the core performed on it")
        self.assertEqual(r["mover"], performed_on_mover, "the page counted another number of "
                         "presses on Mover than the acts the core performed: a refused act was "
                         "delivered, or a performed one landed elsewhere")


if __name__ == "__main__":
    unittest.main()
