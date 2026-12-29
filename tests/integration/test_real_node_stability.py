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

# The second test: a node: grant through a scroll

A `node:` grant's window (#379) is cut from its node's bounds, so a stale
place redirects authority as surely as a wrong id: Firefox sends no
bounds-changed when a page scrolls (shim/include/a11y.h, MOVED WITHOUT A
WORD), and until the collector's relayout sweep the tree kept every node's
place from before the scroll. On the article page, the agent takes an
element from the lower half of the first screen, scrolls the page down, and
asks for a `node:` grant on it. Its capture must show the element where the
tree now places it, pixel for pixel the whole-realm capture's, and black
where the element stood before the scroll, where the whole-realm capture
shows the page.

Watched failing: with the collector before the sweep (the shim of
aeb5c70), in the realm on 2026-12-19, the tree placed the followed link at
(52, 424) after a 342-pixel scroll as before it, and the test stopped on
"moved by less than its own height". With the sweep, the link was at
(52, 82), and all 2166 pixels of its old place were black in the node
grant's capture.

# The third and fourth tests: another element where the held one was

GHSA-xrf2-jw24-f5hh, on `identity-traps.html`. An agent observes a button and
acts on it at the epoch it observed, after the page has put another button
there. In the first the page replaces a dialog by one of the same layout, so
every element is new and the held node must be gone, for the reference, for
the act and for a `node:` grant on it. In the second the page draws other
rows into the same elements, so the node is the same toolkit object and its
id carries, and the act must be `stale`. In both the page's receipt says
that nothing was pressed, and then, as the control, that an act at a fresh
observation is performed on the element it names.

Watched failing, on 2026-12-22 with the core of 967ac72: both stopped at the
act at the observed epoch, which that core performed instead of answering
`stale`.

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

from vitrin_os import Axis, StaleEpoch, click, errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

CORPUS = PAGES / "identity-corpus.html"
ARTICLE = PAGES / "browse-article.html"
TRAPS = PAGES / "identity-traps.html"
#: How far the scroll test turns the wheel, in notches.
SCROLL_NOTCHES = 3

#: P2.2.1's offline re-identification rates, per class, in percent
#: (crates/vitrin-core/tests/fixtures/identity/README.md, "Results").
OFFLINE = {"text": 100.0, "sibling": 100.0, "rerender": 12.3}
#: How far the live rate may be from the offline one, in percentage points.
#: The live session is not the recording: the page has a button and a
#: receipt band the recording lacked, a press moves focus, and the trees are
#: read when the step has settled rather than at a 3 s tick. None of these
#: is read by identity's tiers, so the rates should agree closely; 10
#: points is wide enough for a collector that misses a node in one run and
#: not the other. In rerender only `#app` survives a step (33 of its 268
#: opportunities): every other element is rebuilt under a new source key,
#: which the fingerprint tier never binds (GHSA-xrf2-jw24-f5hh), so a rate
#: well above the offline one is that tier guessing again.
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


def pixel(frame, x: int, y: int) -> tuple[int, int, int]:
    """The (r, g, b) of one view pixel; the wire is little-endian xrgb8888."""
    off = y * frame.stride + x * 4
    return (frame.raw[off + 2], frame.raw[off + 1], frame.raw[off])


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
        """The receipt line once it counts more than `after` presses."""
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
            # A re-render leaves no held element to press: only `#app`, which
            # holds the others, resolves after one.
            if cls != "rerender":
                self.assertGreater(t["receipts"], 0, f"{cls}: no press was read back")
            self.assertLessEqual(
                abs(t["rate"] - OFFLINE[cls]),
                TOLERANCE_PP,
                f"{cls}: the live re-identification rate {t['rate']}% is more than "
                f"{TOLERANCE_PP} points from P2.2.1's offline {OFFLINE[cls]}%: the recorded "
                "corpus does not represent the live chain, which is a finding in itself",
            )

    # -- another element where the held one was ----------------------------------

    @staticmethod
    def _says(tree, text: str) -> bool:
        return any(text in (n.name or "") + (n.value or "") for n in tree)

    def _traps(self):
        """The traps page at rest: a connection, a grant, an observation."""
        core = self.boot(TRAPS)
        conn = core.connect()
        grant = whole_realm_grant(conn)

        def booted(t):
            return (text_of(t, "receipt:0") is not None and self._says(t, "draft.txt")
                    and self._says(t, "Row 3")
                    and all(b.bounds is not None for b in t.find_all("button")))

        return core, conn, grant, self.settle(grant, booted, QUIET_S, 120.0, "the traps page")

    def _press_fresh(self, grant, find, what: str, expected: str) -> None:
        """The control: the same act at a fresh observation is performed, and
        the page says on what."""
        deadline = time.monotonic() + STEP_S
        while True:
            obs = self.settle(grant, lambda t: find(t) is not None, QUIET_S, STEP_S, what)
            try:
                grant.actuate(click(find(obs.tree).id), expected_epoch=obs.version)
                break
            except StaleEpoch as stale:
                self.assertLess(time.monotonic(), deadline, f"{what}: always {stale}")
        self.assertEqual(self._receipt(grant, 0, RECEIPT_S), (1, expected))

    def test_a_replaced_dialogs_button_is_not_the_held_one(self):
        import vitrin_os

        core, conn, grant, obs = self._traps()
        held = obs.tree.find("button", "Delete")
        ref = obs.ref(held)
        scoped = conn.request_grant(
            realm="realm-0", resource=f"node:{held.id}", verbs=("observe", "actuate.pointer"),
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()
        self.assertIsNotNone(scoped.observe_tree().tree.find("button", "Delete"))

        self.click(grant, obs.tree, obs.tree.find("button", "Swap dialog"))
        now = self.settle(grant, lambda t: self._says(t, "thesis.txt"), QUIET_S, STEP_S,
                          "the replaced dialog")
        print(f"\n[identity-traps] dialog: Delete was node {held.id} at {obs.version}, is node "
              f"{now.tree.find('button', 'Delete').id} at {now.version}", flush=True)
        with self.assertRaises(StaleEpoch):
            grant.actuate(click(held.id), expected_epoch=obs.version)
        with self.assertRaises(errors.NodeInvalidated):
            ref.resolve()
        with self.assertRaises(errors.NotGranted):
            scoped.actuate(click(held.id), expected_epoch=now.version)
        self.assertEqual(len(scoped.observe_tree().tree), 0, "the grant followed to a look-alike")
        time.sleep(QUIET_S)
        self.assertIsNotNone(text_of(grant.observe_tree().tree, "receipt:0:"),
                             "an act aimed at draft.txt's Delete reached the page")
        self._press_fresh(grant, lambda t: t.find("button", "Delete"), "the new dialog",
                          "deleted thesis.txt")
        conn.close()
        core.terminate()

    def test_a_redrawn_rows_button_is_stale_at_the_observed_epoch(self):
        import vitrin_os

        core, conn, grant, obs = self._traps()

        def remove_of(row):
            def find(tree):
                for b in tree.find_all("button", "Remove"):
                    if any((k.value or k.name) == row for k in tree.children(tree.parent(b))):
                        return b
                return None
            return find

        held = remove_of("Row 2")(obs.tree)
        self.assertIsNotNone(held, "no Remove beside Row 2")
        # A grant for that one button, asked for while the row says "Row 2".
        scoped = conn.request_grant(
            realm="realm-0",
            resource=f"node:{held.id}",
            verbs=vitrin_os.Verb.OBSERVE | vitrin_os.Verb.ACTUATE_POINTER,
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()
        self.assertEqual(scoped.observe_tree().tree.root.id, held.id)
        self.click(grant, obs.tree, obs.tree.find("button", "Redraw rows"))
        now = self.settle(grant, lambda t: remove_of("New mail")(t) is not None, QUIET_S, STEP_S,
                          "the redrawn rows")
        after = remove_of("Row 1")(now.tree)
        # The trap is set only if the toolkit kept the object and its place.
        self.assertEqual((after.id, after.bounds), (held.id, held.bounds),
                         "Firefox did not keep the row's elements: this test proves nothing")
        print(f"\n[identity-traps] rows: node {held.id} was Remove of Row 2 at {obs.version}, is "
              f"Remove of Row 1 at {now.version}", flush=True)
        with self.assertRaises(StaleEpoch):
            grant.actuate(click(held.id), expected_epoch=obs.version)
        # The grant for Row 2's button is none for Row 1's, however freshly
        # its holder looks.
        with self.assertRaises(errors.NotGranted):
            scoped.actuate(click(held.id), expected_epoch=now.version)
        self.assertEqual(len(scoped.observe_tree().tree.nodes), 0,
                         "a grant for Row 2's Remove shows Row 1's")
        time.sleep(QUIET_S)
        self.assertIsNotNone(text_of(grant.observe_tree().tree, "receipt:0:"),
                             "an act aimed at Row 2's Remove reached the page")
        self._press_fresh(grant, remove_of("Row 2"), "Row 2 where it is now", "removed Row 2")
        conn.close()
        core.terminate()

    def _capture(self, grant, deadline_s: float = 30.0):
        """One capture, waiting out the startup and rate-limit answers."""
        deadline = time.monotonic() + deadline_s
        while True:
            try:
                return grant.observe()
            except errors.NoSurface:
                pass
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.1))
                continue
            if time.monotonic() > deadline:
                self.fail("no capture within %.0fs" % deadline_s)
            time.sleep(0.2)

    def _view_rect(self, tree, node) -> tuple[int, int, int, int]:
        """`node`'s bounds in the view, as `view_point` places them."""
        x, y = self.view_point(tree, node)
        b = node.bounds
        return (x - b.width // 2, y - b.height // 2, b.width, b.height)

    def test_a_node_grant_follows_its_element_through_a_scroll(self):
        import vitrin_os

        core = self.boot(ARTICLE)
        conn = core.connect()
        whole = whole_realm_grant(conn)

        def booted(tree):
            more = tree.find("button", "Load more comments")
            return text_of(tree, "browse:load:0") is not None and more is not None and (
                more.bounds is not None
            )

        obs = self.settle(whole, booted, QUIET_S, 120.0, "the article page's first tree")
        view_h = 768
        names: dict = {}
        for n in obs.tree:
            names[(n.role.name.lower(), n.name)] = names.get((n.role.name.lower(), n.name), 0) + 1
        surface = [n for n in obs.tree.find_all("window") if n.bounds is not None][0].bounds
        picked = None
        for n in obs.tree:
            b = n.bounds
            if (b is None or not n.name or names[(n.role.name.lower(), n.name)] != 1
                    or not 12 <= b.height <= 60 or not 40 <= b.width <= 600
                    or b.x < 0 or b.x + b.width > surface.width):
                continue
            # Firefox keeps nodes it does not show (a closed popup's) in the
            # tree, with bounds off the surface.
            if 0.55 * view_h <= b.y + b.height // 2 <= 0.85 * view_h:
                picked = n
                break
        self.assertIsNotNone(picked, "no element of the first screen's lower half to follow")
        key = (picked.role.name.lower(), picked.name)
        old = self._view_rect(obs.tree, picked)

        # A wheel turned before any press did not scroll the page in the
        # realm (the delta-size session's scrolls all come after its clicks),
        # so the page's marker paragraph, which does nothing, is pressed first.
        marker = [n for n in obs.tree if n.value == "browse:load:0"][0]
        self.click(whole, obs.tree, marker)
        obs = self.settle(whole, lambda t_: True, QUIET_S, STEP_S, "the tree after a press")
        win = [n for n in obs.tree.find_all("window") if n.bounds is not None][0]
        whole.pointer.move(*self.view_point(obs.tree, win))
        whole.pointer.scroll(Axis.VERTICAL, 120 * SCROLL_NOTCHES)

        def scrolled(t):
            m = text_of(t, "browse:scroll:")
            return m is not None and int(m.rsplit(":", 1)[1]) > 0

        obs = self.settle(whole, scrolled, QUIET_S, STEP_S, "the article page after a scroll")
        node = obs.tree.find(*key)
        self.assertIsNotNone(node, f"{key} is gone from the tree after the scroll")
        self.assertEqual(node.id, picked.id, f"{key} changed its node id over a scroll")
        new = self._view_rect(obs.tree, node)
        self.assertGreaterEqual(
            old[1] - new[1], old[3],
            f"{key} moved from {old} to {new}: by less than its own height, so its old "
            "place cannot be told from its new one (a stale tree reports no move at all)",
        )

        scoped = conn.request_grant(
            realm="realm-0",
            resource=f"node:{node.id}",
            verbs=vitrin_os.Verb.OBSERVE,
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()

        def inside(rect):
            x0, y0, w, h = rect
            return [(x, y) for y in range(max(y0, 0), min(y0 + h, view_h))
                    for x in range(max(x0, 0), min(x0 + w, 1024))]

        new_px = inside(new)
        nx0, ny0, nw, nh = new
        old_only = [(x, y) for x, y in inside(old)
                    if not (nx0 <= x < nx0 + nw and ny0 <= y < ny0 + nh)]
        deadline = time.monotonic() + 30.0
        while True:
            frame = self._capture(scoped)
            if any(pixel(frame, x, y) != (0, 0, 0) for x, y in new_px):
                break
            self.assertLess(time.monotonic(), deadline, "every node-scoped capture was black")
            time.sleep(0.2)
        reference = self._capture(whole)

        wrong_new = [(x, y) for x, y in new_px if pixel(frame, x, y) != pixel(reference, x, y)]
        shown_old = [(x, y) for x, y in old_only if pixel(frame, x, y) != (0, 0, 0)]
        page_old = [(x, y) for x, y in old_only if pixel(reference, x, y) != (0, 0, 0)]
        conn.close()
        core.terminate()
        print(f"\n[node-stability] node:{node.id} {key}: {old} before the scroll, {new} after; "
              f"{len(new_px)} px at its new place, {len(wrong_new)} unlike the whole-realm "
              f"capture; {len(old_only)} px of its old place, {len(shown_old)} not black",
              flush=True)
        self.assertTrue(page_old, "the whole-realm capture is black where the element was: "
                        "the check below would prove nothing")
        self.assertEqual(wrong_new[:5], [], "the node grant does not show its element where "
                         "the tree now places it")
        self.assertEqual(shown_old[:5], [], "the node grant still shows the element's place "
                         "from before the scroll: its window did not follow the element")


if __name__ == "__main__":
    unittest.main()
