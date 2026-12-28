# SPDX-License-Identifier: Apache-2.0
"""M2.1's walking skeleton, end to end: a tree the agent can find a node in.

**Component test, not a gate.** The shipped `vitrind` serves the tree, but
the tree comes from `vitrin-mock-shim --tree`, which pushes a synthetic
one-button payload with every frame it commits. That is exactly the seam
M2.1 describes ("a hand-authored tree pushed over `push_tree`") and the plan
gives M2.1 no gate on purpose (docs/plan/02-phase-2-semantic-epochs.md §4).
What it proves is the wiring between three independently written pieces:
the mock shim's serializer, the core's store-and-serve path (P2.1.6) and
the Python SDK's own deserializer and `find` (P2.1.7, #329), over a real
socket and a real sealed memfd. That a real app's tree is found, and that
the node found is the element named, is ★P2.1.9's to prove, against real
Firefox.
"""

from __future__ import annotations

import time
import unittest

from harness import (  # noqa: E402
    ANIMATE_FRAMES,
    MOCK_SHIM,
    IntegrationTest,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

from vitrin_os import NodeRole, errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)


def paced(use, timeout=5.0):
    """One use of the grant, asked again when the core says "too fast".

    `RateLimited` is the core's ordinary answer to a loop that polls faster
    than its grant's rate, and carries how long to wait.
    """
    deadline = time.monotonic() + timeout
    while True:
        try:
            return use()
        except errors.RateLimited as rl:
            wait = max(rl.retry_after_ms, 1) / 1000
            if time.monotonic() + wait >= deadline:
                raise
            time.sleep(wait)


def tree_when_ready(grant, timeout=5.0, poll=0.02):
    """The first tree of a freshly served realm, tolerating the startup race.

    `observe_tree` is refused `NoSurface` until the realm has a view, exactly
    as a capture is (see `harness.capture_when_ready`), so the first one is
    retried until the deadline.
    """
    deadline = time.monotonic() + timeout
    while True:
        try:
            return paced(grant.observe_tree)
        except errors.NoSurface:
            if time.monotonic() >= deadline:
                raise
            time.sleep(poll)


class TreeOnTheWire(IntegrationTest):
    def test_the_agent_finds_the_pushed_node_by_role_and_name(self):
        core = self.core(
            command=MOCK_SHIM,
            args=["--serve", "--animate", str(ANIMATE_FRAMES), "--tree"],
        )
        conn = core.connect()
        grant = whole_realm_grant(conn, verbs=("observe",))

        first = tree_when_ready(grant)
        root = first.tree.root
        self.assertIsNotNone(root, "a shim pushing trees served the empty tree")
        self.assertEqual(len(first.tree), 1)
        # The mock's tree for frame n is a button named "frame n" at the
        # schema page's worked-example geometry.
        self.assertRegex(root.name, r"^frame \d+$")
        node = first.tree.find(role="button", name=root.name)
        self.assertIs(node, root)
        self.assertEqual(node.role, NodeRole.BUTTON)
        self.assertEqual(
            (node.bounds.x, node.bounds.y, node.bounds.width, node.bounds.height),
            (10, 20, 80, 30),
        )
        # The version is the view's epoch (P2.2.3): it moves on every frame,
        # tree, bind and resize, not once per tree. The mock pushes a tree
        # with every frame's commit from frame 0, so frame n's tree is served
        # at an epoch of at least n + 1; the exact number also counts the
        # frames and the bind, and is not pinned here.
        self.assertGreaterEqual(first.version, int(root.name.split()[1]) + 1)

        # A lookup that finds nothing is a value, not an exception.
        self.assertIsNone(first.tree.find("button", "frame -1"))
        self.assertIsNone(first.tree.find("text_input"))

        # The mock animates, so a later tree is a later commit: a stale tree
        # re-served would keep both the version and the name.
        deadline = time.monotonic() + 5.0
        later = paced(grant.observe_tree)
        while later.version == first.version and time.monotonic() < deadline:
            time.sleep(0.02)
            later = paced(grant.observe_tree)
        self.assertGreater(later.version, first.version)
        self.assertNotEqual(later.tree.root.name, root.name)
        self.assertIsNotNone(later.tree.find("button", later.tree.root.name))

        # A tree and a frame are two uses of the one observe verb, side by side.
        frame = paced(grant.observe)
        self.assertEqual((frame.width, frame.height), (320, 200))
        conn.close()

    def test_a_held_node_follows_its_element_not_the_shims_numbering(self):
        """P2.2.1 on the serving path, read through the SDK's `NodeRef`.

        `vitrin-mock-shim --tree-list` pushes, with frame n, a list whose
        shim ids move every frame: `keep` is record 2 + n % 3, because n % 3
        padding items precede it, and `item n` exists in frame n only (see
        `list_tree`). Before the core served its own ids, a reference held
        to `keep` would have resolved, frames later, to whatever list item
        the shim had numbered the same, and one held to `item n` to the next
        frame's item: the same role, so not even the SDK's role check
        would have noticed. The core's ids follow the element (here by
        `source_key`): `keep` resolves to `keep`, and `item n` raises.
        """
        core = self.core(
            command=MOCK_SHIM,
            args=["--serve", "--animate", str(ANIMATE_FRAMES), "--tree-list"],
        )
        conn = core.connect()
        grant = whole_realm_grant(conn, verbs=("observe",))

        def frame(obs):
            return int(obs.tree.root.name.split()[1])

        first = tree_when_ready(grant)
        n0 = frame(first)
        keep = first.tree.find("list_item", "keep")
        gone = first.tree.find("list_item", f"item {n0}")
        self.assertIsNotNone(keep)
        self.assertIsNotNone(gone)
        held_keep = first.ref(keep)
        held_gone = first.ref(gone)

        # A later tree in which the shim numbers `keep` differently.
        deadline = time.monotonic() + 5.0
        later = paced(grant.observe_tree)
        while frame(later) % 3 == n0 % 3 and time.monotonic() < deadline:
            time.sleep(0.02)
            later = paced(grant.observe_tree)
        n1 = frame(later)
        self.assertNotEqual(n1 % 3, n0 % 3, "the mock never moved on")

        now = held_keep.resolve()
        self.assertEqual(now.id, keep.id, "the core id stayed while the shim's moved")
        self.assertEqual(now.name, "keep")
        self.assertIs(later.tree.find("list_item", "keep"), now)
        self.assertIsNotNone(later.tree.find("list_item", f"item {n1}"))
        with self.assertRaises(errors.NodeInvalidated):
            held_gone.resolve()
        self.assertNotIn(gone.id, later.tree.nodes, "an id the core dropped is never reissued")
        conn.close()

    def test_a_realm_that_pushed_no_tree_serves_the_empty_tree_at_version_0(self):
        core = self.core()  # the mock shim without --tree
        conn = core.connect()
        grant = whole_realm_grant(conn, verbs=("observe",))
        obs = tree_when_ready(grant)
        self.assertEqual(obs.version, 0)
        self.assertEqual(len(obs.tree), 0)
        self.assertIsNone(obs.tree.root)
        self.assertIsNone(obs.tree.find("button"))
        conn.close()


if __name__ == "__main__":
    unittest.main()
