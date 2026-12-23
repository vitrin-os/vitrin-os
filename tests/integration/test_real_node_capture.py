# SPDX-License-Identifier: Apache-2.0
"""A `node:` capture never shows the element's neighbour (GHSA-mfwp-6fhv-hw52).

Real `vitrind` -> real `vitrin-shim` -> the pinned Firefox ESR on a page that
scrolls itself (`shim/tests/firefox/pages/node-scroll.html`), driven by the
real SDK, with no mock on any seam. A PROPERTY gate, not a milestone gate.

A `node:` grant's capture is cut from the tree's bounds, and Firefox moves
elements without a word: the pixels of a scroll arrive first and the tree that
fits them when the shim has re-read it. Here every scroll puts a magenta band
exactly where the granted green one was, so a capture cut from the old bounds
is magenta. The core redacts what was drawn since the shim last said its tree
describes the surface (`vitrin_shim_surface.mark_described`), and the whole
frame once an element has moved.

Two claims, and the second keeps the first honest: no capture holds one magenta
pixel, and the granted element is still served between scrolls, at both places
it scrolls to. A core that redacts everything fails the second.

Two shares are printed, not asserted, because they are a cost and depend on the
machine: of captures with nothing of the element, and of the element's pixels
that were black over all captures. `VITRIN_NODE_CAPTURE_QUERY` adds page options
(`scroll=0`, `caret`, `spin`) to measure that cost in other conditions; the
gate itself runs without it.

Skips and fails on firefox_realm.py's terms.
"""

from __future__ import annotations

import os
import time
import unittest

from harness import packed_xrgb, require_binaries, whole_realm_grant

require_binaries()

import vitrin_os  # noqa: E402  (needs PYTHONPATH, which run.sh sets)
from firefox_realm import PAGES, FirefoxRealm  # noqa: E402
from vitrin_os import errors  # noqa: E402

#: The page's two bands, in a capture's byte order (B, G, R, X).
GRANTED = b"\x00\xa0\x00\xff"
SECRET = b"\xff\x00\xff\xff"

#: Ten scrolls at the page's 3 s.
WATCH_S = 30.0


class RealNodeCapture(FirefoxRealm):
    def _capture(self, grant):
        while True:
            try:
                return grant.observe()
            except errors.RateLimited as limited:
                time.sleep(max(limited.retry_after_ms / 1000.0, 0.005))

    def test_a_node_capture_never_shows_the_neighbour(self) -> None:
        query = os.environ.get("VITRIN_NODE_CAPTURE_QUERY", "")
        core = self.boot(PAGES / "node-scroll.html", f"?{query}" if query else "")
        self.spine(core)
        whole = whole_realm_grant(core.connect())
        deadline = time.monotonic() + 120.0
        while True:
            tree = self.observe(whole, deadline).tree
            granted, secret = tree.find("group", "Granted"), tree.find("group", "Secret")
            if granted and secret and granted.bounds and granted.bounds.height == 240:
                break
            self.assertLess(time.monotonic(), deadline, "the page's two bands never appeared")
            time.sleep(0.2)
        scoped = core.connect().request_grant(
            realm="realm-0",
            resource=f"node:{granted.id}",
            verbs=(vitrin_os.Verb.OBSERVE,),
            max_event_rate=60,
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()

        frames = black = leaked = most = 0
        dark_since, longest_dark = None, 0.0
        # The element's pixels in each capture that has any, by the row the
        # first of them is on. The element is whole in the fullest of a row's.
        served: dict[int, list[int]] = {}
        started = time.monotonic()
        while (now := time.monotonic()) - started < WATCH_S:
            frame = self._capture(scoped)
            data = packed_xrgb(frame)
            frames += 1
            shown = data.count(SECRET)
            leaked += shown > 0
            most = max(most, shown)
            at = data.find(GRANTED)
            if at >= 0:
                served.setdefault(at // (frame.width * 4), []).append(data.count(GRANTED))
                dark_since = None
            else:
                black += 1
                dark_since = dark_since or now
                longest_dark = max(longest_dark, time.monotonic() - dark_since)
            time.sleep(0.01)
        shown_share = sum(sum(n) / max(n) for n in served.values())
        tops = sorted(served)
        print(
            f"\n[node-capture] {query or 'scrolling every 3 s'}: {frames} captures in "
            f"{WATCH_S:.0f} s; {leaked} showed the neighbour (most pixels in one: {most}); "
            f"{black} ({100.0 * black / frames:.1f}%) redacted whole, "
            f"longest {longest_dark:.2f} s; {100.0 * (1 - shown_share / frames):.1f}% of the "
            f"element's pixels black over all; it was served at rows {tops}"
        )
        self.assertEqual(
            leaked, 0, f"{leaked} of {frames} captures under node:{granted.id} held pixels of "
            "the element beside it"
        )
        if not query:
            self.assertGreaterEqual(
                len(tops), 2, "the granted element was not served at both places it scrolls to"
            )


if __name__ == "__main__":
    unittest.main()
