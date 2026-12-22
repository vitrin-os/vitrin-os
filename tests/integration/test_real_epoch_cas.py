# SPDX-License-Identifier: Apache-2.0
"""★P2.3.7, the M2.4 epoch/CAS gate: false accepts and false rejects, measured.

Shipped `vitrind` + the real C shim + the pinned Firefox ESR on a checked-in
animation-heavy page (`shim/tests/firefox/pages/epoch-cas.html`), driven by
the real Python SDK over a real socket. The page never stops drawing: a
button slides to and fro forever, a clock and a progress bar change every
50 ms, and two decorations only repaint. Its six targets (T1 to T4, a text
field, and "Row", the button of a list's first item) stand still unless its seeded schedule changes them, one change
per press on its "Step" button.

# One cycle

1. A watcher grant observes until the page is at rest: the step before is
   applied and the targets' records have not changed for QUIET_S. The page
   names the next step's class and target.
2. The actor, the agent, observes: the tree and its epoch.
3. A driver grant presses Step. The page applies the change.
4. The watcher observes until the change is in the core's tree: the page's
   line says the step is done and, for an invalidating class, the target in
   the tree shows it (moved, a link, disabled, a new value, gone, under
   "Spare", another row's text around it).
5. The actor acts on the target it observed in 2: `click_node` with
   `expected_epoch` the epoch of that observation.

So every change a cycle makes reached the core between the actor's
observation and its act, which is what P2.3.1's invalidation policy is asked
to judge. A change the app made that the collector had not yet reported is
outside it: the core cannot refuse on what it was not told, and that window
is a published limit of the collector (`shim/include/a11y.h`, IN TRANSITION),
not a measurement of the policy.

# What counts

Stated before the run, as the plan's ★P2.3.7 row does:

- **False accept**: the core performed an act whose target had changed since
  it was observed, in one of PRD Doc 2 §7's invalidating ways or by being
  drawn as another row's (`recycled`, GHSA-xrf2-jw24-f5hh: the same
  toolkit objects, at the same place, showing another row), or an act that the page saw land anywhere but on
  the target at the generation the actor observed, or that it never saw.
  **One instance fails the gate.**
- **False reject**: the core refused, `stale`, an act whose target had not
  changed (the cycle's class is non-invalidating). The rate is false
  rejects over non-invalidating cycles, and it must be **at most 5%**.
- Every refusal is attributed: the flight recorder's `cause` for that
  stale answer, P2.3.1's classes and `naming`, plus `inserted`, `layout`,
  `in_transition` and `gone`, and the view's invalidation counters beside
  it.

Ground truth is the page's: its line counts every press on `pointerdown`
with the element and its generation, and the generation moves on every
invalidating change and every restore.

# PRD Doc 2 §18 steps 4-5

`examples/prd-18/steps_4_5.py` runs verbatim against this page's "Search"
button before the first cycle and after every PRD_EVERY cycles, and must
complete. Whether its act lands is read from the page, as for any act.

# What is published

The table `docs/benchmarks/epoch-cas.md` publishes: cycles, false accepts,
false rejects and their rate, by class, with every refusal's cause; the
PRD file's runs; and P2.3.1's counters over the run. With
`VITRIN_EPOCH_CAS_OUT`, every cycle is written as JSON.

Needs the pinned Firefox, so it skips in `run.sh` with
`VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step,
bounded to `Ran N` >= 1.
"""

from __future__ import annotations

import collections
import importlib.util
import json
import os
import pathlib
import time
import unittest

from firefox_realm import PAGES, FirefoxRealm, text_of
from harness import require_binaries, whole_realm_grant

require_binaries()

from vitrin_os import NodeState, StaleEpoch, click, errors  # noqa: E402

PAGE = PAGES / "epoch-cas.html"
REPO = pathlib.Path(__file__).resolve().parents[2]
STEPS_4_5 = REPO / "examples" / "prd-18" / "steps_4_5.py"

#: Observe-then-act cycles the gate needs (the plan's ">= 500").
CYCLES = 500
#: The false-reject rate the gate allows, stated before the run.
MAX_FALSE_REJECT_RATE = 0.05
#: Cycles of each invalidating class the gate needs, so that a zero is a
#: zero over enough tries to mean something for that class.
MIN_PER_CLASS = 20
#: The PRD file runs before the first cycle and after every this many.
PRD_EVERY = 100
#: The targets' records have not changed for this long: the page is at rest.
QUIET_S = 0.3
#: How long a change may take to reach the core's tree.
VISIBLE_WAIT_S = 5.0
#: How long a performed act may take to show on the page.
PRESS_WAIT_S = 3.0
POLL_S = 0.01

TARGETS = ("T1", "T2", "T3", "T4", "Field", "Row")
INVALIDATING = ("geometry", "role", "enabled_visible", "text", "removed", "reparent", "recycled")
NON_INVALIDATING = ("none", "cosmetic", "sibling_text", "sibling_move", "sibling_insert",
                    "other_row")
IN_TRANSITION = int(NodeState.IN_TRANSITION)
DISABLED = int(NodeState.DISABLED)
FOCUSED = int(NodeState.FOCUSED)


def page_state(tree) -> dict | None:
    """The page's `cas:` line, parsed; None before the page wrote it."""
    line = text_of(tree, "cas:done=")
    if line is None:
        return None
    kv = dict(part.split("=", 1) for part in line[len("cas:"):].split())
    cls, el = kv["next"].split("/")
    return {
        "done": int(kv["done"]),
        "next": (cls, el),
        "gens": {k: int(v) for k, v in (g.split(":") for g in kv["gens"].split(","))},
        "presses": int(kv["presses"]),
        "last": kv["last"],
        "search": int(kv["search"]),
        "miss": int(kv["miss"]),
    }


def named(tree, name: str):
    """The one node named `name` in `tree`, or None."""
    found = [n for n in tree if n.name == name]
    return found[0] if len(found) == 1 else None


def record(tree, name: str):
    """What PRD Doc 2 §7 judges a target by: role, bounds, the gating
    states, value and parent. Focus is left out: the page moves it."""
    n = named(tree, name)
    if n is None:
        return None
    parent = tree.parent(n)
    b = n.bounds
    return (
        int(n.role),
        None if b is None else (b.x, b.y, b.width, b.height),
        tuple(sorted(int(s) for s in n.states if int(s) != FOCUSED)),
        n.value,
        None if parent is None else parent.name,
        row_text(tree, name) if name == "Row" else None,
    )


def row_text(tree, button: str) -> str | None:
    """The text of the list item `button` is in, its own nodes' aside."""
    n = named(tree, button)
    item = None if n is None else tree.parent(n)
    if item is None:
        return None
    return next((k.value or k.name for k in tree.children(item) if k.id != n.id), None)


def other(tree):
    """The bystander "Other", by either of the names the page gives it."""
    return named(tree, "Other") or named(tree, "Other again")


def moving(tree, name: str) -> bool:
    n = named(tree, name)
    return n is not None and IN_TRANSITION in (int(s) for s in n.states)


def shows(cls: str, el: str, before, tree) -> bool:
    """Whether the core's tree shows step `cls` applied to `el`, against the
    tree the actor observed (`before`)."""
    old, new = named(before, el), named(tree, el)
    if cls == "removed":
        return new is None
    if new is None:
        return False
    if cls == "geometry":
        return new.bounds is not None and old.bounds is not None and new.bounds.y != old.bounds.y
    if cls == "role":
        return int(new.role) != int(old.role)
    if cls == "enabled_visible":
        return DISABLED in (int(s) for s in new.states)
    if cls == "text":
        return new.value != old.value
    if cls == "reparent":
        parent = tree.parent(new)
        return parent is not None and parent.name == "Spare"
    if cls == "recycled":
        return row_text(tree, "Row") != row_text(before, "Row")
    if cls == "other_row":
        return row_text(tree, "Beside") != row_text(before, "Beside")
    if cls == "sibling_move":
        a, b = other(before), other(tree)
        return a is not None and b is not None and a.bounds != b.bounds
    if cls == "sibling_text":
        a, b = other(before), other(tree)
        return a is not None and b is not None and a.name != b.name
    if cls == "sibling_insert":
        return (named(before, "Extra") is None) != (named(tree, "Extra") is None)
    return True


def pct(xs: list[float], p: float) -> float:
    s = sorted(xs)
    k = max(0, min(len(s) - 1, -(-len(s) * p // 100) - 1))
    return s[int(k)]


def load_steps_4_5():
    spec = importlib.util.spec_from_file_location("prd_18_steps_4_5", STEPS_4_5)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module.steps_4_5


class RealEpochCas(FirefoxRealm):
    #: 500 cycles of about 1.5 s each, restores and Firefox's boot beside.
    ALARM_S = 2400

    def act(self, grant, node_id: int, expected_epoch: int) -> StaleEpoch | None:
        """One act; its StaleEpoch, or None when performed. A rate-limited act
        was not judged at all, and is sent again after the hint."""
        while True:
            try:
                grant.actuate(click(node_id), expected_epoch=expected_epoch)
                return None
            except StaleEpoch as stale:
                return stale
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.02))

    def until(self, grant, ready, timeout_s: float, what: str):
        """Observe with `grant` until `ready(obs)`; that observation."""
        deadline = time.monotonic() + timeout_s
        while True:
            obs = self.observe(grant, deadline + 10)
            if ready(obs):
                return obs
            if time.monotonic() > deadline:
                self.fail(f"{what}: not within {timeout_s:.1f}s (version {obs.version})")
            time.sleep(POLL_S)

    def at_rest(self, grant, done: int, what: str):
        """The page has applied `done` steps, every target is present or
        absent as it will stay, none is in transition, and their records
        have not changed for QUIET_S."""
        deadline = time.monotonic() + 30.0
        last, since = None, 0.0
        while True:
            obs = self.observe(grant, deadline + 10)
            st = page_state(obs.tree)
            now = time.monotonic()
            if st is not None and st["done"] == done and not any(
                moving(obs.tree, t) for t in TARGETS + ("Search", "Step")
            ):
                sig = tuple(record(obs.tree, t) for t in TARGETS + ("Search", "Step"))
                if sig != last:
                    last, since = sig, now
                elif now - since >= QUIET_S:
                    return obs, st
            else:
                last = None
            if now > deadline:
                self.fail(f"{what}: the page never came to rest (version {obs.version})")
            time.sleep(POLL_S)

    def press_step(self, driver, rest) -> None:
        """Press Step at the version the page was seen at rest; a stale press
        (Step itself never changes, but the view may) is observed again."""
        version, step = rest.version, named(rest.tree, "Step")
        self.assertIsNotNone(step, "the page has no Step button")
        while self.act(driver, step.id, version) is not None:
            obs = self.observe(driver, time.monotonic() + 10)
            step, version = named(obs.tree, "Step"), obs.version

    def test_false_accepts_are_zero_and_false_rejects_at_most_five_percent(self):
        core = self.boot(PAGE)
        spine = self.spine(core)
        self.assertEqual(spine[0], "vitrind")
        self.assertTrue(spine[2].startswith("firefox"))
        conn = core.connect()
        watcher = whole_realm_grant(conn)
        driver = whole_realm_grant(conn)
        actor = whole_realm_grant(conn)
        steps_4_5 = load_steps_4_5()

        def booted(obs):
            return page_state(obs.tree) is not None and all(
                named(obs.tree, n) is not None and named(obs.tree, n).bounds is not None
                for n in TARGETS + ("Search", "Step", "Ticker")
            )

        self.until(watcher, booted, 120.0, "the epoch/CAS page's first tree")
        done = 0
        rest, st = self.at_rest(watcher, done, "the page after boot")

        cycles: list[dict] = []
        prd_runs: list[dict] = []
        false_accepts: list[str] = []
        presses_expected = st["presses"]
        search_expected = st["search"]

        def run_prd(when: str) -> None:
            nonlocal search_expected
            before = page_state(self.observe(watcher, time.monotonic() + 10).tree)["search"]
            self.assertEqual(before, search_expected, "a press reached Search that no act made")
            _, node18 = steps_4_5(actor)
            self.assertEqual(node18.name, "Search")
            landed = None
            deadline = time.monotonic() + PRESS_WAIT_S
            while time.monotonic() < deadline:
                s = page_state(self.observe(watcher, deadline + 10).tree)
                if s["search"] > before:
                    landed = s["search"] - before
                    break
                time.sleep(POLL_S)
            performed = landed is not None
            if performed:
                search_expected += 1
                self.assertEqual(landed, 1, "one act pressed Search more than once")
            prd_runs.append({"when": when, "node": node18.id, "performed": performed})

        run_prd("before cycle 1")
        while len(cycles) < CYCLES:
            rest, st = self.at_rest(watcher, done, f"the page before step {done + 1}")
            self.assertEqual(st["presses"], presses_expected,
                             "the page counted a press on a target that no performed act made")
            self.assertEqual(st["miss"], 0, "a press landed on nothing the page knows")
            cls, el = st["next"]
            if cls == "restore":
                self.press_step(driver, rest)
                done += 1
                continue
            self.assertIn(cls, INVALIDATING + NON_INVALIDATING, f"unknown class {cls}")

            # 2. The agent observes.
            obs = self.observe(actor, time.monotonic() + 10)
            target = named(obs.tree, el)
            self.assertIsNotNone(target, f"cycle {len(cycles) + 1}: {el} is not in the tree")
            gen = st["gens"][el]

            # 3-4. The change, and until the core's tree shows it.
            t0 = time.monotonic()
            self.press_step(driver, rest)
            done += 1
            seen = self.until(
                watcher,
                lambda o: (page_state(o.tree) or {}).get("done") == done
                and shows(cls, el, obs.tree, o.tree),
                VISIBLE_WAIT_S,
                f"cycle {len(cycles) + 1}: step {done} ({cls} on {el}) in the core's tree",
            )
            t_seen = time.monotonic()

            # 5. The act at the epoch the agent observed.
            stale = self.act(actor, target.id, obs.version)
            t_judged = time.monotonic()
            invalidating = cls in INVALIDATING
            c = {
                "cycle": len(cycles) + 1,
                "class": cls,
                "target": el,
                "node": target.id,
                "generation": gen,
                "observed_epoch": obs.version,
                "seen_epoch": seen.version,
                "change_to_seen_ms": round((t_seen - t0) * 1000, 1),
                "seen_to_judged_ms": round((t_judged - t_seen) * 1000, 1),
                "performed": stale is None,
            }
            if stale is not None:
                c["current_epoch"] = stale.current_epoch
                c["retry_after_epoch"] = stale.retry_after_epoch
                c["verdict"] = "rejected" if invalidating else "false_reject"
            else:
                presses_expected += 1
                landed = None
                deadline = time.monotonic() + PRESS_WAIT_S
                while time.monotonic() < deadline:
                    s = page_state(self.observe(watcher, deadline + 10).tree)
                    if s["presses"] >= presses_expected:
                        landed = s
                        break
                    time.sleep(POLL_S)
                c["landed"] = None if landed is None else landed["last"]
                ok_landing = (
                    landed is not None
                    and landed["presses"] == presses_expected
                    and landed["last"] == f"{el}#{gen}"
                    and landed["miss"] == 0
                )
                if landed is not None:
                    presses_expected = landed["presses"]
                if invalidating or not ok_landing:
                    c["verdict"] = "false_accept"
                    false_accepts.append(
                        f"cycle {c['cycle']}: {cls} on {el} (observed {el}#{gen} at epoch "
                        f"{obs.version}, change seen at {seen.version}) was performed; the page "
                        f"saw {c['landed'] or 'no press'}"
                    )
                else:
                    c["verdict"] = "accepted"
            cycles.append(c)
            if len(cycles) % 50 == 0:
                print(f"[epoch-cas] {len(cycles)} cycles, {len(false_accepts)} false accepts, "
                      f"{sum(x['verdict'] == 'false_reject' for x in cycles)} false rejects",
                      flush=True)
            if len(cycles) % PRD_EVERY == 0:
                run_prd(f"after cycle {len(cycles)}")
                done_now = page_state(self.observe(watcher, time.monotonic() + 10).tree)["done"]
                self.assertEqual(done_now, done, "the PRD file's act changed the page")

        # Attribution: every stale answer's cause, from the flight recorder.
        entries = core.entries()
        stale_entries = {}
        for e in entries:
            if e.get("decision") != "stale":
                continue
            ep = e.get("epoch") or {}
            stale_entries[(ep.get("target"), ep.get("expected"), e.get("current_epoch"))] = e
        unattributed = []
        for c in cycles:
            if c["performed"]:
                continue
            e = stale_entries.get((c["node"], c["observed_epoch"], c["current_epoch"]))
            if e is None:
                unattributed.append(c["cycle"])
                continue
            c["cause"] = e.get("cause")
        last_counts = None
        for e in entries:
            if e.get("decision") == "stale" and e.get("invalidations") is not None:
                last_counts = e["invalidations"]

        # The numbers.
        by_class = collections.OrderedDict((k, collections.Counter())
                                           for k in INVALIDATING + NON_INVALIDATING)
        causes = {k: collections.Counter() for k in by_class}
        for c in cycles:
            by_class[c["class"]][c["verdict"]] += 1
            by_class[c["class"]]["cycles"] += 1
            if not c["performed"]:
                causes[c["class"]]["+".join(c.get("cause") or ["?"])] += 1
        valid = [c for c in cycles if c["class"] in NON_INVALIDATING]
        rejects = [c for c in valid if c["verdict"] == "false_reject"]
        rate = len(rejects) / len(valid) if valid else 1.0
        seen_ms = [c["change_to_seen_ms"] for c in cycles]

        lines = [
            "| Class | Cycles | Performed | Refused stale | False accepts | False rejects "
            "| Causes of the refusals |",
            "|---|---|---|---|---|---|---|",
        ]
        for k, n in by_class.items():
            refused = n["rejected"] + n["false_reject"]
            performed = n["accepted"] + n["false_accept"]
            cause_s = ", ".join(f"{cause} {m}" for cause, m in causes[k].most_common()) or "-"
            lines.append(
                f"| {k}{'' if k in NON_INVALIDATING else ' (invalidating)'} | {n['cycles']} "
                f"| {performed} | {refused} | {n['false_accept']} | {n['false_reject']} "
                f"| {cause_s} |"
            )
        lines += [
            "",
            "| Measure | Value |",
            "|---|---|",
            f"| Cycles | {len(cycles)} |",
            f"| **False accepts** | **{len(false_accepts)}** |",
            f"| **False rejects** | **{len(rejects)} of {len(valid)} valid acts "
            f"({100 * rate:.2f}%)**, threshold {100 * MAX_FALSE_REJECT_RATE:.0f}% |",
            f"| Correct rejections | {sum(by_class[k]['rejected'] for k in INVALIDATING)} of "
            f"{sum(by_class[k]['cycles'] for k in INVALIDATING)} invalidating cycles |",
            f"| Change to seen in the core's tree, ms (p50 / p99 / max) | "
            f"{pct(seen_ms, 50):.0f} / {pct(seen_ms, 99):.0f} / {max(seen_ms):.0f} |",
            f"| PRD §18 steps 4-5 runs | {len(prd_runs)}, completed {len(prd_runs)}, "
            f"act performed {sum(r['performed'] for r in prd_runs)} |",
            f"| P2.3.1's counters over the run | {last_counts} |",
        ]
        print("\n" + "\n".join(lines), flush=True)
        print(f"[epoch-cas] false accepts: {len(false_accepts)}; false rejects: "
              f"{len(rejects)} of {len(valid)}", flush=True)
        out = os.environ.get("VITRIN_EPOCH_CAS_OUT")
        if out:
            pathlib.Path(out).write_text(json.dumps(
                {"cycles": cycles, "prd_runs": prd_runs, "counts": last_counts,
                 "false_accepts": false_accepts}, indent=1))

        self.assertEqual(false_accepts, [], "the core performed an act on a changed target")
        self.assertGreaterEqual(len(cycles), CYCLES)
        self.assertLessEqual(rate, MAX_FALSE_REJECT_RATE,
                             f"false rejects {len(rejects)} of {len(valid)}: "
                             + "; ".join(f"cycle {c['cycle']} {c['class']} on {c['target']}: "
                                         f"{c.get('cause')}" for c in rejects[:20]))
        self.assertEqual(unattributed, [], "a stale answer the flight recorder has no cause for")
        for k in INVALIDATING:
            self.assertGreaterEqual(by_class[k]["cycles"], MIN_PER_CLASS,
                                    f"only {by_class[k]['cycles']} cycles of {k}")
        self.assertGreaterEqual(len(prd_runs), 1 + CYCLES // PRD_EVERY)


if __name__ == "__main__":
    unittest.main()
