# SPDX-License-Identifier: Apache-2.0
"""★P2.2.8: the node-stability gate, M2.3's correctness half.

Shipped `vitrind` + the real C shim + the pinned Firefox ESR, driven by the
real Python SDK over a real socket through P2.2.1's identity corpus
(`identity-corpus.html?driven#all`: 24 traces of the three mutation
classes, one step per press on the page's "Next step" button). Before each
step the agent holds a reference (`TreeObservation.ref`) to every element
the page labels; after the step it resolves each one. A reference must
either resolve to the same element or raise `NodeInvalidated`. A
reference that resolves to another element is a **silent mis-binding**,
and one anywhere in the corpus fails the gate.

# Ground truth comes from the app, twice

Every element a trace makes carries `aria-description="t:LABEL"`, which
names the logical element and survives a re-render that rebuilds it
(identity-corpus.html says how). The core's identity never reads it: the
fingerprint reads no description and the source key is Firefox's own
object, so the label is evidence identity cannot have used.

1. **The tree's description.** A resolved reference whose node's label
   differs from the held node's label, or that has a label on one side
   only, is a mis-binding.
2. **The app's own answer** (the plan's "acting through it and reading the
   app's answer", the form-target technique from P1.9.8). Each step, one
   resolved reference is clicked at its bounds, translated to the view, and
   the page's receipt band names the element the press landed on. A receipt
   that names another element is a mis-binding the core cannot have agreed
   with itself about: the page wrote it.

The receipt check is a sample (one element a step, chosen in rotation),
not every reference, because a press costs a round trip through Firefox
and the session must fit CI's budget. The description check covers every
held reference.

# What is judged

Pairs of consecutive trees **within one trace**, as P2.2.1's offline
measurement judges them: a trace's first step replaces the whole of #app
with the next trace's elements, and labels are unique within one tree,
not across traces. An **opportunity** is a label held once and present
once after the step; it is **re-identified** when the reference resolves
to the node with that label. The per-class rates are compared with
P2.2.1's published offline rates
(`crates/vitrin-core/tests/fixtures/identity/README.md`) within
TOLERANCE_PP percentage points. A larger divergence fails the gate: it
means the recorded corpus does not represent the live chain, which the
plan names as a finding in itself.

# Skip-or-fail policy

`firefox_realm.py`'s: skip with `VITRIN_SKIP_FIREFOX_GATE=1` or with no
`VITRIN_C_SHIM_BIN`; fail when the shim is named and it or the pinned
Firefox is missing.
"""

from __future__ import annotations

import time
import unittest

from firefox_realm import PAGES, FirefoxRealm, text_of
from harness import require_binaries, whole_realm_grant

require_binaries()

from vitrin_os import errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

CORPUS = PAGES / "identity-corpus.html"

#: P2.2.1's offline re-identification rates, per class, in percent
#: (crates/vitrin-core/tests/fixtures/identity/README.md, "Results").
OFFLINE = {"text": 100.0, "sibling": 100.0, "rerender": 60.4}
#: How far the live rate may be from the offline one, in percentage points.
#: The live session is not the recording: the page has a button and a
#: receipt band the recording lacked, a press moves focus, and the trees are
#: read when the step has settled rather than at a 3 s tick. None of these
#: is read by identity's tiers, so the rates should agree closely; 10
#: points is wide enough for a collector that misses a node in one run and
#: not the other, and narrow enough that a tier which stopped carrying
#: (rerender's fingerprint tier is 129 of its 162) is caught.
TOLERANCE_PP = 10.0

QUIET_S = 1.0
STEP_S = 30.0
RECEIPT_S = 10.0

#: Roles a press must not land on: a link changes the URL, a combo box or a
#: menu opens a popup that outlives the step, and a disclosure changes the
#: page's own state, which the next step's mutation does not expect.
UNSAFE_ROLES = {
    "link", "combo_box", "editable_combo_box", "list_box", "list_box_option",
    "menu_list_option", "menu", "menu_item", "disclosure_triangle", "details",
}


def label_of(node) -> str | None:
    d = node.description
    return d[2:] if d and d.startswith("t:") else None


def has_labelled_descendant(tree, node) -> bool:
    """Whether a labelled element lies inside `node`: a press at a container's
    centre lands on whatever child is there, and the receipt names that child,
    so only an element with no labelled element inside it is pressed."""
    stack = list(node.children)
    while stack:
        nid = stack.pop()
        if nid not in tree:
            continue
        kid = tree[nid]
        if label_of(kid) is not None:
            return True
        stack.extend(kid.children)
    return False


def labels(tree) -> dict[str, int]:
    """label -> how many nodes carry it."""
    out: dict[str, int] = {}
    for n in tree:
        lab = label_of(n)
        if lab is not None:
            out[lab] = out.get(lab, 0) + 1
    return out


class RealNodeStability(FirefoxRealm):
    """A held reference resolves to the same element or raises NodeInvalidated."""

    ALARM_S = 1200

    def _receipt(self, driver, after: int, deadline_s: float):
        """The receipt band once it counts more than `after` presses."""
        deadline = time.monotonic() + deadline_s
        while True:
            obs = self.observe(driver, deadline)
            r = text_of(obs.tree, "receipt:")
            if r is not None:
                _, n, lab = r.split(":", 2)
                if int(n) > after:
                    return int(n), lab
            if time.monotonic() > deadline:
                self.fail(f"the receipt band did not count press {after + 1} within "
                          f"{deadline_s:.0f}s (it reads {r!r}): the press never reached the page")
            time.sleep(0.1)

    def test_a_held_node_resolves_to_its_element_or_raises(self):
        core = self.boot(CORPUS, "?driven#all")
        spine = self.spine(core)
        self.assertEqual(spine[0], "vitrind")
        self.assertTrue(spine[2].startswith("firefox"))
        conn = core.connect()
        driver = whole_realm_grant(conn)
        holder = whole_realm_grant(conn)

        def booted(tree):
            nxt = tree.find("button", "Next step")
            return text_of(tree, "corpus:boot:0") is not None and nxt is not None and (
                nxt.bounds is not None
            )

        obs = self.settle(driver, booted, QUIET_S, 120.0, "the corpus page's first tree")
        held_obs = holder.observe_tree()
        marker = "corpus:boot:0"
        presses = 0
        tally = {c: {"pairs": 0, "opportunities": 0, "reidentified": 0, "invalidated": 0,
                     "receipts": 0} for c in OFFLINE}
        misbound: list[str] = []
        held: list = []  # (label, NodeRef, role)
        rotation = 0

        while True:
            # Hold every labelled element of the tree as it stands.
            held = []
            held_labels = labels(held_obs.tree)
            for n in held_obs.tree:
                lab = label_of(n)
                if lab is not None:
                    held.append((lab, held_obs.ref(n), n.role.name.lower()))
            prev_trace = marker.split(":")[1]

            # One step.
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
            held_obs = holder.observe_tree()
            trace = marker.split(":")[1]
            if trace != prev_trace:
                continue  # a new trace: nothing held belongs to it
            cls = trace.split("/", 1)[0]
            t = tally[cls]
            t["pairs"] += 1
            now_labels = labels(held_obs.tree)

            # The tree's evidence, for every held reference.
            resolved = []
            for lab, ref, role in held:
                try:
                    node = ref.resolve()
                except errors.NodeInvalidated:
                    node = None
                once = held_labels.get(lab) == 1 and now_labels.get(lab) == 1
                if node is None:
                    t["invalidated"] += 1
                    if once:
                        t["opportunities"] += 1
                    continue
                got = label_of(node)
                if got != lab:
                    misbound.append(f"{marker}: held {lab!r} ({role}) resolved to node "
                                    f"{node.id} labelled {got!r} (tree)")
                    continue
                if once:
                    t["opportunities"] += 1
                    t["reidentified"] += 1
                resolved.append((lab, node))

            # The app's evidence, for one of them.
            safe = [
                (lab, n) for lab, n in resolved
                if n.role.name.lower() not in UNSAFE_ROLES and n.bounds is not None
                and n.bounds.width > 2 and n.bounds.height > 2
                and n.bounds.y > nxt.bounds.y
                and not has_labelled_descendant(held_obs.tree, n)
            ]
            if safe:
                safe.sort(key=lambda x: x[0])
                lab, node = safe[rotation % len(safe)]
                rotation += 1
                self.click(holder, held_obs.tree, node)
                presses, answered = self._receipt(driver, presses, RECEIPT_S)
                t["receipts"] += 1
                if answered != lab:
                    misbound.append(f"{marker}: held {lab!r} resolved to node {node.id}; a "
                                    f"press at its bounds landed on {answered!r} (receipt)")
                # The tree the next step's references are held on includes the press.
                obs = self.settle(driver, lambda t_: True, QUIET_S, STEP_S, "the tree after a press")
                held_obs = holder.observe_tree()

        conn.close()
        core.terminate()

        lines = []
        for cls, t in tally.items():
            rate = 100.0 * t["reidentified"] / max(t["opportunities"], 1)
            t["rate"] = round(rate, 1)
            lines.append(
                f"| `{cls}` | {t['pairs']} | {t['opportunities']} | {t['reidentified']} "
                f"({rate:.1f}%) | {OFFLINE[cls]}% | {t['invalidated']} | {t['receipts']} |"
            )
        print(
            "\n[node-stability] live chain, per class:\n"
            "| Class | Tree pairs | Opportunities | Re-identified | Offline (P2.2.1) "
            "| Invalidated | Receipts read |\n|---|---|---|---|---|---|---|\n"
            + "\n".join(lines)
            + f"\n[node-stability] silent mis-bindings: {len(misbound)}",
            flush=True,
        )

        self.assertEqual(
            misbound, [],
            "silent mis-bindings: a held reference resolved to another element. One fails the "
            "gate (P2.2.8):\n  " + "\n  ".join(misbound),
        )
        for cls, t in tally.items():
            self.assertGreater(t["opportunities"], 0, f"{cls}: no opportunity was judged")
            self.assertGreater(t["receipts"], 0, f"{cls}: no press was read back")
            self.assertLessEqual(
                abs(t["rate"] - OFFLINE[cls]),
                TOLERANCE_PP,
                f"{cls}: the live re-identification rate {t['rate']}% is more than "
                f"{TOLERANCE_PP} points from P2.2.1's offline {OFFLINE[cls]}%: the recorded "
                "corpus does not represent the live chain, which is a finding in itself",
            )


if __name__ == "__main__":
    unittest.main()
