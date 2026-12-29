# SPDX-License-Identifier: Apache-2.0
"""P2.2.9 (#408): an agent reads all of a long text, and never acts on an old one.

Shipped `vitrind` + the real C shim + the pinned GTK 4 and GPUI (AccessKit)
fixtures of the coverage matrix, driven by the real Python SDK over a real
socket. Each app holds a 438,000-byte text in its "Notes" field, focused, and
applies what this test writes to the text's file as an edit
(`VITRIN_A11Y_NOTES`; GTK 4 speaks AT-SPI itself, GPUI exports an AccessKit
`TextRun` a line, as its editors do).

# What is asserted, for each app

1. **The text is served whole.** The field has no `value`; its `text_run`
   children's values, joined, are the file byte for byte, and each is at most
   4096 bytes. Read as an agent reads it, in the SDK's pages (P2.2.10, #410),
   it is the same file, and no page of the outline or of the text is over
   16 KB.
2. **An edit costs what it changed.** One line of the middle is rewritten.
   Until the agent is served the new text every reply is a delta of under
   16 KB, and at most two runs differ from before.
3. **An act aimed at the old text is refused.** `type_into` at the epoch the
   agent held before that edit is `stale`, the flight recorder names the
   text as the cause, and the field's text is as it was. The same act at the
   newest epoch is performed.
4. **A text that is cut says so.** The file grows past the 1 MiB the shim
   holds: what is served is the start of it and ends in a run with no `value`.
   Cut back to the first text, it is served whole again and says nothing.

Watched failing on 2026-12-28 (GTK 4): with the core comparing a text target's
`value` alone, as it did before #408, 3 is red, the `type_into` is performed.

It runs where the fixtures are, in CI's `semantic-coverage` job, and skips
elsewhere for that module's reason. A fixture that is missing there fails.
"""

from __future__ import annotations

import os
import time
import unittest

import test_semantic_coverage as coverage
from harness import IN_REALM_HOME, whole_realm_grant

from vitrin_os import NodeRole, NodeState, StaleEpoch, errors, type_into  # noqa: E402

LINES = 7300
#: One byte past what a `value` holds is enough; an edit at half is far past.
EDITED = LINES // 2
MIRROR_BYTES = 1 << 20
DELTA_BYTES = 16 * 1024
PAGE_BYTES = 16 * 1024
#: From a change of the file to the agent's tree: the app looks every 100 ms.
WAIT_S = 60.0
#: No node has changed for this long: the window is laid out.
REST_S = 2.0


def document(lines: int = LINES) -> str:
    """60 bytes a line, two characters of them not ASCII."""
    return "".join(f"{i:05d} The quick brown fox jumps over the lazy dog. éç abc\n"
                   for i in range(lines))


def notes_of(tree):
    """The form's one multi-line field, "Notes". By role: GTK 4 exports no name for it."""
    return tree.find("multiline_text_input")


def runs_of(tree, node) -> list:
    """The runs that carry `node`'s text, as page 12 says to read them."""
    runs = []
    for child in tree.children(node):
        if child.role is not NodeRole.TEXT_RUN or child.bounds or child.name:
            break
        runs.append(child)
    return runs


def text_of(tree, node) -> tuple[str, bool]:
    """`node`'s text, and whether that is all of it."""
    if node.value is not None:
        return node.value, True
    runs = runs_of(tree, node)
    return "".join(r.value or "" for r in runs), not runs or runs[-1].value is not None


def type_at(grant, node_id: int, epoch: int) -> None:
    """Type into the node as it was at `epoch`. Observing and acting share one
    rate ceiling, and the observations before this one may have reached it: a
    use refused for that delivered nothing, so it is sent again."""
    deadline = time.monotonic() + WAIT_S
    while True:
        try:
            grant.actuate(type_into(node_id, "typed"), expected_epoch=epoch)
            return
        except errors.RateLimited as e:
            if time.monotonic() > deadline:
                raise
            time.sleep(max(e.retry_after_ms, 1) / 1000)


class LongText(coverage.Columns):
    def until(self, grant, ready, what: str) -> list:
        """Observe until `ready(tree, notes)`; every observation on the way."""
        seen, deadline = [], time.monotonic() + WAIT_S
        while time.monotonic() < deadline:
            obs = coverage.observe(grant)
            if obs is not None:
                seen.append(obs)
                notes = notes_of(obs.tree)
                if notes is not None and ready(obs.tree, notes):
                    return seen
            time.sleep(coverage.POLL_S)
        notes = notes_of(seen[-1].tree) if seen else None
        text, whole = text_of(seen[-1].tree, notes) if notes else ("", False)
        self.fail(f"{what} within {WAIT_S:.0f} s; last seen: {notes}, {len(text)} characters, "
                  f"whole={whole}, states={sorted(notes.states) if notes else None}")

    def read_in_pages(self, tree, node) -> str:
        """`node` found in the outline, and its text read 200 lines at a time."""
        rows, after = [], None
        while True:
            page = tree.outline(after=after)
            self.assertLess(len(str(page).encode()), PAGE_BYTES)
            rows += page.rows
            after = page.next_cursor
            if after is None:
                break
        row = next(row for row in rows if row.id == node.id)
        self.assertEqual(row.child_count, len(node.children))
        text, line = "", 1
        while line is not None:
            page = tree.text(tree[row.id], start_line=line)
            self.assertLess(len(str(page).encode()), PAGE_BYTES)
            text += page.text
            line = page.next_line
        self.assertEqual(row.text_bytes, len(text.encode()))
        return text

    def check_app(self, key: str, echoes: bool) -> None:
        try:
            first = document()
            core, home, version = self.boot(
                key, coverage.read_pin(coverage.TOOLKITS_PIN),
                env={"VITRIN_A11Y_NOTES": f"{IN_REALM_HOME}/notes.txt",
                     "VITRIN_A11Y_TICK_MS": "0"},
                files={"notes.txt": first})
        except coverage.FixtureMissing as e:
            self.fail(f"{key}: {e}")

        def write(text: str) -> None:
            part = home / "notes.part"
            part.write_text(text, encoding="utf-8", newline="")
            os.replace(part, home / "notes.txt")

        def shows(text: str):
            return lambda tree, notes: text_of(tree, notes) == (text, True)

        conn = core.connect()
        self.addCleanup(conn.close)
        grant = whole_realm_grant(conn, verbs=("observe", "actuate.text"))

        # 1. Whole. And at rest: a layout that still settles moves epochs too.
        settled = [time.monotonic(), None]

        def at_rest(tree, notes) -> bool:
            now = [(n.id, n.bounds, n.states, n.value) for n in tree]
            if now != settled[1]:
                settled[:] = [time.monotonic(), now]
            return (shows(first)(tree, notes) and NodeState.FOCUSED in notes.states
                    and time.monotonic() - settled[0] >= REST_S)

        old = self.until(grant, at_rest, f"{key}: the {len(first.encode())}-byte text was not "
                         "served whole, in a focused field of a window at rest")[-1]
        notes = notes_of(old.tree)
        self.assertIsNone(notes.value)
        before = {r.id: r.value for r in runs_of(old.tree, notes)}
        self.assertGreater(len(before), 100)
        self.assertLessEqual(max(len(v.encode()) for v in before.values()), 4096)
        self.assertEqual(self.read_in_pages(old.tree, notes), first)

        # 2. One line, far past byte 4096.
        lines = first.splitlines(keepends=True)
        lines[EDITED] = lines[EDITED].replace("quick brown fox", "slow red vixen")
        second = "".join(lines)
        write(second)
        seen = self.until(grant, shows(second), f"{key}: the edited text was not served whole")
        new = seen[-1]
        for obs in seen:
            self.assertIsNotNone(obs.base_version, "a full tree was sent for a one-line edit")
            self.assertLess(obs.size, DELTA_BYTES)
        after = {r.id: r.value for r in runs_of(new.tree, new.tree[notes.id])}
        changed = {i for i in before.keys() | after.keys() if before.get(i) != after.get(i)}
        self.assertTrue(1 <= len(changed) <= 2, f"{len(changed)} runs changed")

        # 3. The epoch the agent held before the edit.
        with self.assertRaises(StaleEpoch):
            type_at(grant, notes.id, old.epoch)
        stale = [e for e in core.entries() if e.get("decision") == "stale"]
        self.assertEqual(len(stale), 1)
        self.assertIn("text", stale[0]["cause"])
        kept = self.until(grant, lambda *_: True, "no tree")[-1]
        self.assertEqual(text_of(kept.tree, kept.tree[notes.id]), (second, True))
        type_at(grant, notes.id, kept.epoch)
        if echoes:
            self.until(grant, lambda tree, n: len(text_of(tree, n)[0]) == len(second) + 5
                       and "typed" in text_of(tree, n)[0], f"{key}: the typed text did not arrive")

        # 4. Past the mirror, and back.
        longer = document(MIRROR_BYTES // 60 + 1000)
        write(longer)
        cut = self.until(grant, lambda tree, n: not text_of(tree, n)[1],
                         f"{key}: a text over 1 MiB was not marked as cut")[-1]
        start, whole = text_of(cut.tree, cut.tree[notes.id])
        self.assertFalse(whole)
        self.assertTrue(longer.startswith(start))
        self.assertGreater(len(start.encode()), MIRROR_BYTES - 4)
        self.assertFalse(cut.tree.text(cut.tree[notes.id]).whole)
        write(first)
        self.until(grant, shows(first), f"{key}: the text was not whole again")

        print(f"long-text: {key} ({version}): {len(first.encode())} bytes in {len(before)} runs, "
              f"{len(changed)} changed by one line, deltas {[o.size for o in seen]}", flush=True)
        conn.close()
        core.terminate()

    def test_gtk4(self):
        self.check_app("gtk4", echoes=True)

    def test_gpui(self):
        # The form's fields are drawn, not edited: a performed act types nothing.
        self.check_app("gpui", echoes=False)


if __name__ == "__main__":
    unittest.main()
