# SPDX-License-Identifier: Apache-2.0
"""★P2.2.7: the delta-size measurement, the headline number of M2.3.

Shipped `vitrind` + the real C shim + the pinned Firefox ESR, driven by the
real Python SDK through a scripted browsing session over a checked-in,
offline page corpus. The number is the size of what an agent receives when
it observes the tree again after one step of the session: the
`observe_tree` reply as the core serves it, a delta against the tree that
agent was served before (P2.2.4), read off the wire as `tree_ready`'s
`size` (`TreeObservation.size`). Beside each delta is the full-tree
baseline: the canonical encoding of the same tree at the same version,
which is what a full `observe_tree` would have carried.

The acceptance (docs/plan/02-phase-2-semantic-epochs.md, P2.2.7): the
median delta is at most 8 KB, the full distribution and the full-tree
baseline are published, with the ratio. The test fails when the median is
over 8 KB; it does not report a larger number as a success (plan R2.2:
publish the number and the cause, never relax the threshold after seeing
it). The numbers are published in docs/benchmarks/semantic-deltas.md, from
this test's own printed table.

# The session

Two pages from `shim/tests/firefox/pages/`, one realm each:

1. **The identity corpus** (`identity-corpus.html?driven#all`): P2.2.1's
   24 traces of the three mutation classes (in-place text updates, sibling
   inserts and removals, full single-page-app re-renders), played one step
   per press on the page's "Next step" button. Every step is measured.
2. **An article-sized page** (`browse-article.html`): several hundred
   nodes, and the actions a browsing agent takes on such a page: loading
   more comments, filtering the contents by typing, sorting a table,
   opening and closing a disclosure, paging a directory, and scrolling.

Both are needed. The corpus pages are small: their whole tree is about
7.5 KB, under the threshold, so on the corpus alone the threshold could
not fail. The article page is where a full tree is large and a delta has
room to be large too. Each page's median is asserted on its own, and so is
the session's.

A step is measured once it is over: a second grant (the driver) presses,
types or scrolls, and observes until the page's marker names the step and
the tree has stopped changing (`FirefoxRealm.settle`). Only then does the
measured grant observe. So each measured delta covers one whole step, as
an agent that observes, acts and observes again would receive it, and
never a slice of one, which would make the deltas smaller than an agent's.

# What it does not cover

Cross-document navigation (a new page replaces the tree; how the core
serves that is P2.2.2's resync rules, not a delta's size), and pages much
larger than the article page. Both are stated on the benchmark page.

# Skip-or-fail policy

`firefox_realm.py`'s: skip with `VITRIN_SKIP_FIREFOX_GATE=1` or with no
`VITRIN_C_SHIM_BIN`; fail when the shim is named and it or the pinned
Firefox is missing.
"""

from __future__ import annotations

import json
import math
import os
import time
import unittest

from firefox_realm import PAGES, FirefoxRealm, text_of
from harness import require_binaries, whole_realm_grant

require_binaries()

from vitrin_os import Axis  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

#: The acceptance threshold: median delta bytes.
THRESHOLD = 8 * 1024

#: A step is over when the tree has not changed for this long.
QUIET_S = 1.0
#: How long one step may take to show.
STEP_S = 30.0

CORPUS = PAGES / "identity-corpus.html"
ARTICLE = PAGES / "browse-article.html"

#: The article session: (what, how, the marker the page shows after it).
#: Scrolling comes last because it takes the toolbar off the screen.
ARTICLE_STEPS = [
    ("more", ("click", "button", "Load more comments"), "browse:more:15"),
    ("more", ("click", "button", "Load more comments"), "browse:more:25"),
    ("filter", ("type", "Filter sections", "a"), "browse:filter:a"),
    ("filter", ("type", "Filter sections", "r"), "browse:filter:ar"),
    ("filter", ("click", "button", "Clear filter"), "browse:filter:-"),
    ("sort", ("click", "button", "Sort table"), "browse:sort:population"),
    ("sort", ("click", "button", "Sort table"), "browse:sort:area"),
    ("sort", ("click", "button", "Sort table"), "browse:sort:city"),
    ("refs", ("click", "button", "Show references"), "browse:refs:open"),
    ("refs", ("click", "button", "Show references"), "browse:refs:closed"),
    ("page", ("click", "button", "Next page"), "browse:page:2"),
    ("page", ("click", "button", "Next page"), "browse:page:3"),
    ("page", ("click", "button", "Next page"), "browse:page:4"),
    ("scroll", ("scroll", 3), "browse:scroll:"),
    ("scroll", ("scroll", 3), "browse:scroll:"),
    ("scroll", ("scroll", -3), "browse:scroll:"),
]


def pct(values, p: float) -> int:
    """Nearest-rank percentile: the smallest value with p of them at or below it."""
    ordered = sorted(values)
    return ordered[max(0, math.ceil(p * len(ordered)) - 1)]


def summary(rows) -> dict:
    deltas = [r["delta"] for r in rows]
    fulls = [r["full"] for r in rows]
    return {
        "steps": len(rows),
        "delta_p50": pct(deltas, 0.5),
        "delta_p90": pct(deltas, 0.9),
        "delta_max": max(deltas),
        "full_p50": pct(fulls, 0.5),
        "full_p90": pct(fulls, 0.9),
        "full_max": max(fulls),
        "ratio_total": round(sum(fulls) / sum(deltas), 1),
        "ratio_p50": round(pct(fulls, 0.5) / pct(deltas, 0.5), 1),
        "resyncs": sum(1 for r in rows if not r["was_delta"]),
    }


def table(groups) -> str:
    head = (
        "| Part | Steps | Delta p50 | Delta p90 | Delta max | Full tree p50 | Full tree p90 "
        "| Full tree max | Full/delta, totals | Full/delta, medians | Full-tree replies |\n"
        "|---|---|---|---|---|---|---|---|---|---|---|\n"
    )
    lines = []
    for name, s in groups:
        lines.append(
            f"| {name} | {s['steps']} | {s['delta_p50']} | {s['delta_p90']} | {s['delta_max']} "
            f"| {s['full_p50']} | {s['full_p90']} | {s['full_max']} | {s['ratio_total']}x "
            f"| {s['ratio_p50']}x | {s['resyncs']} |"
        )
    return head + "\n".join(lines)


class RealSemanticDeltaSize(FirefoxRealm):
    """The session's delta sizes, against the full tree, under 8 KB at the median."""

    ALARM_S = 1200

    def _measure(self, measured, rows, part, cls, label):
        obs = measured.observe_tree()
        full = len(obs._cache.canonical())
        rows.append(
            {
                "part": part,
                "class": cls,
                "step": label,
                "version": obs.version,
                "nodes": len(obs.tree),
                "delta": obs.size,
                "full": full,
                "was_delta": obs.base_version is not None,
            }
        )
        return obs

    def _first(self, measured):
        """The measured grant's first observation: a full tree, which also
        checks the baseline: the full tree's size on the wire is the
        canonical encoding's length."""
        obs = measured.observe_tree()
        self.assertIsNone(obs.base_version, "a grant's first observe_tree is a full tree")
        self.assertEqual(
            obs.size,
            len(obs._cache.canonical()),
            "the full-tree baseline is the canonical encoding of the tree the SDK holds; for "
            "a full reply it must be byte for byte the size the core served",
        )
        return obs

    def _corpus(self, rows) -> list[str]:
        core = self.boot(CORPUS, "?driven#all")
        spine = self.spine(core)
        conn = core.connect()
        driver = whole_realm_grant(conn)
        measured = whole_realm_grant(conn)

        def booted(tree):
            return (
                text_of(tree, "corpus:boot:0") is not None
                and tree.find("button", "Next step") is not None
                and tree.find("button", "Next step").bounds is not None
            )

        obs = self.settle(driver, booted, QUIET_S, 120.0, "the corpus page's first tree")
        self._first(measured)
        marker = "corpus:boot:0"
        while True:
            nxt = obs.tree.find("button", "Next step")
            self.click(driver, obs.tree, nxt)
            prev = marker
            obs = self.settle(
                driver,
                lambda t, prev=prev: (m := text_of(t, "corpus:")) is not None and m != prev,
                QUIET_S,
                STEP_S,
                f"the corpus step after {prev}",
            )
            marker = text_of(obs.tree, "corpus:")
            if marker == "corpus:end:0":
                break
            name = marker.split(":", 1)[1]
            cls = name.split("/", 1)[0]
            self._measure(measured, rows, "corpus", cls, name)
        conn.close()
        core.terminate()
        return list(spine)

    def _article(self, rows) -> list[str]:
        core = self.boot(ARTICLE)
        spine = self.spine(core)
        conn = core.connect()
        driver = whole_realm_grant(conn)
        measured = whole_realm_grant(conn)

        def booted(tree):
            more = tree.find("button", "Load more comments")
            return text_of(tree, "browse:load:0") is not None and more is not None and (
                more.bounds is not None
            )

        obs = self.settle(driver, booted, QUIET_S, 120.0, "the article page's first tree")
        first = self._first(measured)
        print(f"\n[delta-size] article page: {len(first.tree)} nodes, full tree {first.size} B",
              flush=True)
        for cls, how, want in ARTICLE_STEPS:
            prev = text_of(obs.tree, "browse:")
            if how[0] == "click":
                self.click(driver, obs.tree, obs.tree.find(how[1], how[2]))
            elif how[0] == "type":
                field = obs.tree.find("text_input", how[1])
                self.click(driver, obs.tree, field)
                driver.text.type(how[2])
            else:
                # Scroll over the page's middle, where the content is.
                win = [n for n in obs.tree.find_all("window") if n.bounds is not None][0]
                x, y = self.view_point(obs.tree, win)
                driver.pointer.move(x, y)
                driver.pointer.scroll(Axis.VERTICAL, 120 * how[1])

            def ready(t, prev=prev, want=want, how=how):
                m = text_of(t, "browse:")
                if m is None or m == prev:
                    return False
                if how[0] != "scroll":
                    return m == want
                # A scroll is over when the page reports an offset on the
                # side the wheel turned: how far one notch goes is
                # Firefox's, not the session's.
                if not m.startswith(want):
                    return False
                was = int(prev.rsplit(":", 1)[1]) if prev and prev.startswith(want) else 0
                now = int(m.rsplit(":", 1)[1])
                return now > was if how[1] > 0 else now < was

            obs = self.settle(driver, ready, QUIET_S, STEP_S, f"the article step {want!r}")
            self._measure(measured, rows, "article", cls, text_of(obs.tree, "browse:"))
        conn.close()
        core.terminate()
        return list(spine)

    def test_median_delta_is_at_most_8_kb(self):
        rows: list[dict] = []
        t0 = time.monotonic()
        try:
            spine = self._corpus(rows)
            self.assertEqual(spine[0], "vitrind")
            self.assertTrue(spine[2].startswith("firefox"))
            self._article(rows)
        except BaseException:
            # A session that stopped part way still says what it measured.
            print("[delta-size] stopped after these steps: " + json.dumps(rows), flush=True)
            raise
        took = time.monotonic() - t0

        corpus = [r for r in rows if r["part"] == "corpus"]
        article = [r for r in rows if r["part"] == "article"]
        # The corpus has 24 traces of 128 trees, so 128 steps; the page plays
        # every one, and a session that lost some measured fewer.
        self.assertEqual(len(corpus), 128, "the corpus session measured a step count other "
                         "than the corpus's 128 trees")
        self.assertEqual(len(article), len(ARTICLE_STEPS))

        groups = [("Session", summary(rows)), ("Identity corpus", summary(corpus))]
        for cls in ("text", "sibling", "rerender"):
            groups.append((f"corpus: {cls}", summary([r for r in corpus if r["class"] == cls])))
        groups.append(("Article page", summary(article)))
        for cls in ("more", "filter", "sort", "refs", "page", "scroll"):
            groups.append((f"article: {cls}", summary([r for r in article if r["class"] == cls])))
        print(f"\n[delta-size] {len(rows)} steps in {took:.0f}s; bytes:\n" + table(groups),
              flush=True)
        print("[delta-size] every step: " + json.dumps(rows), flush=True)
        out = os.environ.get("VITRIN_DELTA_SIZE_OUT")
        if out:
            with open(out, "w") as fh:
                json.dump({"groups": dict(groups), "rows": rows}, fh, indent=1)

        for name, s in groups[:2] + [g for g in groups if g[0] == "Article page"]:
            self.assertLessEqual(
                s["delta_p50"],
                THRESHOLD,
                f"{name}: the median delta is {s['delta_p50']} bytes, over the {THRESHOLD}-byte "
                "threshold P2.2.7 sets. Publish the number and its cause; do not move the "
                "threshold (plan R2.2).",
            )


if __name__ == "__main__":
    unittest.main()
