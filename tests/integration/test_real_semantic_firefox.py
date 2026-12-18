# SPDX-License-Identifier: Apache-2.0
"""★P2.1.9's semantic gate: find a real element in real Firefox and prove the
node is that element (#331). One of the two gates that close rung M2.2.

The shipped `vitrind` execs the real C shim, which runs the pinned Firefox ESR
on `shim/tests/firefox/pages/semantic-gate.html` with the shim's own private
accessibility bus (a real `dbus-daemon`). The shim's collector walks Firefox's
AT-SPI tree, normalizes it and pushes it; the core serves it; the real Python
SDK reads it over a real Unix socket with `observe_tree` and calls
`find("button", "Charlie")`. No mock on any seam: the shim is matched by inode
against `VITRIN_C_SHIM_BIN`, never the bare `Core()` that defaults to
`vitrin-mock-shim`.

**`find` returning a node is not evidence that the node is the right one** (the
P1.9.8 lesson applied to semantics), so the gate closes the loop through
pixels, in three steps:

1. **The bounds are where the pixels are.** The node's bounds are in the
   surface's buffer coordinates (docs/protocol/12-semantic-nodes.md); E2.1's
   core does not translate them. The gate translates them itself with the
   core's one placement rule (`ViewGeometry::place`: the surface centred in the
   rows below the trusted band, 1:1), taking the surface's size from the
   window node's own bounds, and then checks every target, not only Charlie,
   against the agent's capture: inside each translated rectangle (inset by
   INSET px) every pixel is that element's colour, and in a ring OUTSIDE px
   beyond it none is. A translation, a coordinate type or a band height that
   is off by more than a few pixels fails here, before anything is clicked.
2. **The click lands on that element alone.** The agent clicks the centre of
   Charlie's translated rectangle. The page repaints a clicked element, and
   only it, in #ff00ff.
3. **Only that element answered.** In the agent's next captures Charlie's
   rectangle turns #ff00ff, every other target keeps its colour, and every
   pixel that changed inside the document's rectangle lies inside Charlie's.

The page is built so a wrong node cannot pass: a link is also named "Charlie"
(a lookup by name alone is ambiguous; only the role tells them apart), and
each element has its own colour, so a node that is Bravo's or the link's
fails step 1 or step 3 by colour.

# What it rests on (R2.7, stated here as the issue requires)

The assertion rests on **repo-authored page content inside third-party
Firefox**. Firefox, its accessibility engine and its AT-SPI bridge are third
party; the page, its colours and its click handler are this repository's. A
page that lied (painted a response it was never clicked for, or named an
element after another) could make the gate agree with itself. The
mitigations: the page is small and has no other code; every target is checked
before and after, so a page that repaints anything else fails; and the
watched-failing list below freezes the receipt (`?frozen`: the page takes the
click and paints nothing), which turns the gate RED, not green.

# Watched failing (P1.9.8; plan §5 D12 item 4)

Mock-freeness proves what a gate is wired to, never what it discriminates.
Each breakage below was made and the gate watched RED before it was cited
(2026-12-18, the real chain in a realm, Firefox ESR 140.12), with the line
it failed on:

1. **Receipt frozen (R2.7):** `VITRIN_SEMANTIC_GATE_PAGE_QUERY=frozen` loads
   the page with `?frozen`, which takes the click and paints nothing ->
   "step 3: Charlie never answered: its view rect (520, 133, 160, 96) did not
   turn #ff00ff".
2. **Names swapped:** `VITRIN_SEMANTIC_GATE_PAGE_QUERY=swap`, so the button
   named "Charlie" is the blue one -> "step 1: ... ('button', 'Charlie'):
   view rect (280, 133, 160, 96) should be #ffff00 ... '#0000ff'".
3. **Wrong node:** `_bounds_of` takes the last node named "Charlie" whatever
   its role (the link) -> "step 1: ... ('button', 'Charlie'): view rect
   (520, 309, 160, 96) should be #ffff00 ... '#ff8800'".
4. **No band offset:** RESERVED_ROWS = 0 in this file -> "step 1: ...
   ('button', 'Alpha'): view rect (40, 129, 160, 96) should be #00ff00 ...
   '#444444'", and the element's colour found in the ring below it.
5. **No GetExtents read:** `shim/src/a11y.c` with R_IFACES never issuing
   R_EXTENTS -> the page's nodes have no bounds -> "no tree in which all five
   page elements, a window and the page's document have bounds".
6. **No late re-read:** the collector before its LATE RE-READ (a11y.h), so
   Firefox's first answer, -1,-1,-1,-1, stays -> the same "no tree ... have
   bounds" line, with every page element listed as "no bounds". This is how
   the gate first ran, before the collector was fixed.

Tried and NOT discriminating, so not cited: GetExtents asked for
ATSPI_COORD_TYPE_PARENT instead of WINDOW stayed GREEN. Firefox answers any
coordinate type but WINDOW in screen coordinates, and under the shim the
window's screen origin is 0,0, so the numbers are the same. A toolkit for
which they differ is not this gate's to measure.

`VITRIN_SEMANTIC_GATE_PAGE_QUERY` exists only to reproduce the first two; any
value it takes makes the gate stricter or red, never green.

# Skip-or-fail policy (test_real_firefox.py's, unchanged)

- `VITRIN_SKIP_FIREFOX_GATE=1` -> skip (the explicit opt-out).
- `VITRIN_C_SHIM_BIN` unset -> skip.
- `VITRIN_C_SHIM_BIN` set but not an executable -> fail.
- `VITRIN_C_SHIM_BIN` set and the pinned Firefox absent -> **fail**.
"""

from __future__ import annotations

import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

from harness import (
    IN_REALM_HOME,
    CoreFailed,
    IntegrationTest,
    await_shims,
    children_of,
    comm_of,
    descendant_named,
    exe_identity,
    file_identity,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

from vitrin_os import errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
FF_DIR = REPO_ROOT / "shim" / "tests" / "firefox"
PAGE = FF_DIR / "pages" / "semantic-gate.html"
PROFILE_TEMPLATE = FF_DIR / "profile.user.js"

#: The page's <title>: Firefox names its document node after it.
PAGE_TITLE = "Vitrin semantic gate"

#: The realm view, hence the captured frame: test_real_firefox.py's size.
REALM_SIZE = "1024x768"

#: Rows the core keeps above the client: the trusted band's
#: (`consent::TRUST_BAND_HEIGHT`), and no status strip, since this session
#: passes no `--status`. Not read from the core, which has no reply that
#: carries it to an ordinary agent; step 1 checks every target's edges
#: against the capture, so a band of another height turns the gate red
#: rather than leaving it clicking beside the target.
RESERVED_ROWS = 8

#: The target, and the page's other elements, by (role, name) -> colour.
#: Colours as the page's CSS writes them (semantic-gate.html).
TARGET = ("button", "Charlie")
ELEMENTS = {
    ("button", "Alpha"): (0x00, 0xFF, 0x00),
    ("button", "Bravo"): (0x00, 0x00, 0xFF),
    ("button", "Charlie"): (0xFF, 0xFF, 0x00),
    ("button", "Delta"): (0x00, 0xFF, 0xFF),
    ("link", "Charlie"): (0xFF, 0x88, 0x00),
}
#: What a clicked element repaints to; no element starts as it.
HIT = (0xFF, 0x00, 0xFF)
#: The page's elements measure 160x96 CSS px; at Firefox's 1:1 scale here the
#: bounds must say so, which also pins that the bounds are device pixels.
ELEMENT_SIZE = (160, 96)

#: Step 1's margins, in pixels: every pixel at least INSET inside a translated
#: rectangle must be the element's colour, and none in the ring from OUTSIDE
#: to OUTSIDE + RING beyond it may be.
INSET = 2
OUTSIDE = 2
RING = 4

#: A tree is settled when the five elements' bounds are the same in two
#: observations this far apart.
SETTLE_S = 1.0
#: Boot attempts; only a `helper_timeout` refusal is retried (real_core).
BOOTS = 5

#: Deadlines. Firefox on software WebRender takes seconds to first paint.
TREE_DEADLINE_S = 120.0
ANSWER_DEADLINE_S = 15.0

#: The environment test_real_firefox.py gives Firefox, for the reasons it
#: gives. The page is opened as file://, bound read-only into the realm.
BASE_ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
    "MOZ_ENABLE_WAYLAND": "1",
    "GDK_BACKEND": "wayland",
    "MOZ_ACCELERATED": "0",
    "LIBGL_ALWAYS_SOFTWARE": "1",
    "MOZ_CRASHREPORTER_DISABLE": "1",
}

#: Preferences this gate adds to the shared profile. A realm refuses nested
#: user namespaces (K9b), so Firefox's content sandbox runs without them and
#: Firefox says so in a notification bar above the page, some time after the
#: page has laid out. The bar pushes the page down without a bounds-changed
#: signal, so the bounds the gate read would no longer be where the pixels
#: are, and step 1 would fail on a fact about the realm, not about the tree.
#: Only the warning is turned off; the sandbox is not touched.
GATE_PREFS = ('user_pref("security.sandbox.warn_unprivileged_namespaces", false);\n',)


def trunc_half(n: int) -> int:
    """`n / 2` truncated toward zero, as `layout::place`'s i64 division is."""
    return n // 2 if n >= 0 else -((-n) // 2)


def place(view: tuple[int, int], surface: tuple[int, int]) -> tuple[int, int]:
    """Where a surface's top-left lands in the view: `ViewGeometry::place`.

    Centred in the rows below the reserved ones, 1:1, offset down by them
    (crates/vitrin-core/src/view.rs, scene/layout.rs).
    """
    usable_h = view[1] - RESERVED_ROWS
    return (
        trunc_half(view[0] - surface[0]),
        trunc_half(usable_h - surface[1]) + RESERVED_ROWS,
    )


def pixel(frame, x: int, y: int) -> tuple[int, int, int]:
    """The (r, g, b) of one view pixel; the wire is little-endian xrgb8888."""
    off = y * frame.stride + x * 4
    b, g, r = frame.raw[off], frame.raw[off + 1], frame.raw[off + 2]
    return (r, g, b)


def rect_pixels(frame, rect):
    """Every (x, y) of `rect` = (x, y, w, h) that lies inside the frame."""
    x0, y0, w, h = rect
    for y in range(max(y0, 0), min(y0 + h, frame.height)):
        for x in range(max(x0, 0), min(x0 + w, frame.width)):
            yield x, y


def ring_pixels(frame, rect, gap: int, width: int):
    """The pixels of a `width`-wide ring starting `gap` px outside `rect`."""
    x0, y0, w, h = rect
    outer = (x0 - gap - width, y0 - gap - width, w + 2 * (gap + width), h + 2 * (gap + width))
    inner = (x0 - gap, y0 - gap, w + 2 * gap, h + 2 * gap)
    ix0, iy0, iw, ih = inner
    for x, y in rect_pixels(frame, outer):
        if not (ix0 <= x < ix0 + iw and iy0 <= y < iy0 + ih):
            yield x, y


def inset(rect, by: int):
    x, y, w, h = rect
    return (x + by, y + by, w - 2 * by, h - 2 * by)


def _named_nodes(tree, limit: int = 60) -> list[str]:
    """`role "name" bounds` for a tree's named nodes, for a failure message."""
    if tree is None:
        return ["(no tree)"]
    out = []
    for role in ("window", "root_web_area", "button", "link"):
        for n in tree.find_all(role):
            b = n.bounds
            where = "no bounds" if b is None else f"({b.x}, {b.y}, {b.width}, {b.height})"
            out.append(f"{role} {n.name!r} {where}")
    return out[:limit]


def hexc(c) -> str:
    return "#%02x%02x%02x" % c


class RealSemanticFirefox(IntegrationTest):
    """find("button", "Charlie") in real Firefox, proved by a click only it answers."""

    def setUp(self) -> None:
        super().setUp()
        signal.alarm(0)
        signal.alarm(300)

        if os.environ.get("VITRIN_SKIP_FIREFOX_GATE") == "1":
            self.skipTest("VITRIN_SKIP_FIREFOX_GATE=1 (explicit opt-out)")
        shim = os.environ.get("VITRIN_C_SHIM_BIN")
        if not shim:
            self.skipTest(
                "VITRIN_C_SHIM_BIN is unset: no built C shim to run the real chain against. "
                "Build it (meson setup shim/build shim && meson compile -C shim/build) and "
                "point the variable at shim/build/vitrin-shim."
            )
        self.shim_bin = pathlib.Path(shim)
        if not (self.shim_bin.is_file() and os.access(self.shim_bin, os.X_OK)):
            self.fail(
                f"VITRIN_C_SHIM_BIN={shim} does not name an executable C shim. It is set, so a "
                "real run was requested; refusing to skip a requested gate (CI misconfig)."
            )
        self.firefox_bin = self._resolve_firefox()

        self.work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-semff-"))
        self.addCleanup(shutil.rmtree, self.work, ignore_errors=True)
        self.core_log = self.work / "core.log"
        # The profile is the realm's private storage (test_real_firefox.py
        # says why), pre-created 0700 down the chain before the core boots.
        self.rt = self.work / "rt"
        self.rt.mkdir()
        self.profile = self.rt / "data" / "vitrin" / "realms" / "realm-0"
        self.profile.mkdir(parents=True)
        for part in (self.rt / "data", self.rt / "data" / "vitrin", self.profile.parent):
            part.chmod(0o700)
        self.profile.chmod(0o700)
        user_js = PROFILE_TEMPLATE.read_text() + "".join(GATE_PREFS)
        (self.profile / "user.js").write_text(user_js)
        self.env = dict(BASE_ENV)
        # VITRIN_SEMANTIC_GATE_KEEP=DIR keeps the core's log and the shim's
        # mirror dump (a11y.h, THE DUMP) there: a diagnostic, off by default,
        # that changes nothing the gate asserts.
        keep = os.environ.get("VITRIN_SEMANTIC_GATE_KEEP")
        if keep:
            self.env["VITRIN_SHIM_A11Y_MIRROR"] = f"{IN_REALM_HOME}/a11y-mirror.txt"
            self.addCleanup(self._keep, pathlib.Path(keep))

    def _keep(self, where: pathlib.Path) -> None:
        where.mkdir(parents=True, exist_ok=True)
        for src in (self.core_log, self.profile / "a11y-mirror.txt"):
            if src.is_file():
                shutil.copy(src, where / src.name)

    def _resolve_firefox(self) -> str:
        """The pinned Firefox, verified offline (test_real_firefox.py's two calls)."""
        fetch = FF_DIR / "fetch-esr.sh"
        printed = subprocess.run(["bash", str(fetch), "--print"], capture_output=True, text=True)
        binary = printed.stdout.strip()
        if printed.returncode != 0 or not binary:
            self.fail(f"fetch-esr.sh --print failed: {printed.stderr.strip()}")
        if not (os.path.isfile(binary) and os.access(binary, os.X_OK)):
            self.fail(
                f"the pinned Firefox is not present at {binary}, but VITRIN_C_SHIM_BIN is set so "
                "a real run was requested. Fetch it (bash shim/tests/firefox/fetch-esr.sh) or "
                "decline this gate with VITRIN_SKIP_FIREFOX_GATE=1."
            )
        verify = subprocess.run(["bash", str(fetch), "--verify-only"], capture_output=True, text=True)
        if verify.returncode != 0:
            self.fail(
                "the pinned Firefox failed offline verification "
                f"(fetch-esr.sh --verify-only):\n{verify.stdout}\n{verify.stderr}"
            )
        return binary

    def real_core(self):
        url = PAGE.resolve().as_uri()
        query = os.environ.get("VITRIN_SEMANTIC_GATE_PAGE_QUERY", "")
        if query:
            url += "?" + query
        # Only a `helper_timeout` refusal is retried, as the coverage
        # matrix does: the core refuses a realm whose confinement helper
        # takes over 250 ms, which a loaded machine can cause, and this gate
        # measures a tree and a click, not spawn time.
        for attempt in range(1, BOOTS + 1):
            try:
                return self.core(
                    size=REALM_SIZE,
                    shim=str(self.shim_bin),
                    command=str(pathlib.Path(self.firefox_bin).resolve()),
                    args=["--profile", IN_REALM_HOME, "--no-remote", url],
                    env_allow=tuple(self.env),
                    extra_env=self.env,
                    binds=(str(PAGE.resolve().parent),),
                    runtime_dir=str(self.rt),
                    log_file=str(self.core_log),
                )
            except CoreFailed as e:
                if "helper_timeout" not in str(e) or attempt == BOOTS:
                    raise
                print(f"semantic-firefox: helper_timeout, boot {attempt} of {BOOTS}",
                      file=sys.stderr, flush=True)
                time.sleep(2.0 * attempt)

    def _spine(self, core):
        """`vitrind -> vitrin-shim -> firefox`, the shim matched by inode, and
        the shim's private accessibility bus a real `dbus-daemon` it spawned."""
        found = await_shims(core.pid, timeout=20.0)
        shim_pid = found[0] if found else None
        self.assertIsNotNone(
            shim_pid, f"the core forked no shim; children were {children_of(core.pid)}"
        )
        self.assertEqual(
            exe_identity(shim_pid),
            file_identity(self.shim_bin),
            f"the realm's shim (pid {shim_pid}, comm {comm_of(shim_pid)!r}) is not the C shim "
            f"this gate named ({self.shim_bin}) -- vitrin-mock-shim must appear nowhere here",
        )
        ff_pid = descendant_named(shim_pid, "firefox", timeout=40.0)
        self.assertIsNotNone(ff_pid, "the C shim never fork/exec'd firefox")
        bus_pid = descendant_named(shim_pid, "dbus-daemon", timeout=20.0)
        self.assertIsNotNone(
            bus_pid,
            "the C shim spawned no dbus-daemon: the tree this gate reads comes over the "
            "shim's private accessibility bus (P2.1.3), and that bus is a real dbus-daemon",
        )
        return shim_pid, ff_pid, bus_pid

    # -- the tree -------------------------------------------------------------

    def _bounds_of(self, tree):
        """{(role, name): (x, y, w, h)} for the page's elements found with bounds,
        plus the window's size; None while the tree is not yet the page's."""
        found = {}
        for role, name in ELEMENTS:
            try:
                node = tree.find(role, name)
            except errors.AmbiguousMatch:
                self.fail(
                    f"find({role!r}, {name!r}) matched more than one node: the page has one of "
                    "each, so the tree carries a stale or duplicated node"
                )
            if node is None or node.bounds is None:
                return None
            b = node.bounds
            found[(role, name)] = (b.x, b.y, b.width, b.height)
        windows = [n for n in tree.find_all("window") if n.bounds is not None]
        doc = tree.find("root_web_area", PAGE_TITLE)
        if not windows or doc is None or doc.bounds is None:
            return None
        w = windows[0].bounds
        d = doc.bounds
        found["window"] = (w.x, w.y, w.width, w.height)
        found["document"] = (d.x, d.y, d.width, d.height)
        return found

    def _settled_tree(self, grant):
        """Observe until the page's elements have the same bounds twice, SETTLE_S apart."""
        deadline = time.monotonic() + TREE_DEADLINE_S
        last, last_at, seen, last_tree = None, 0.0, "no tree", None
        while time.monotonic() < deadline:
            try:
                obs = grant.observe_tree()
            except errors.NoSurface:
                time.sleep(0.2)
                continue
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.1))
                continue
            seen = f"version {obs.version}, {len(obs.tree)} nodes"
            last_tree = obs.tree
            bounds = self._bounds_of(obs.tree)
            now = time.monotonic()
            if bounds is None:
                last = None
            elif bounds != last:
                last, last_at = bounds, now
            elif now - last_at >= SETTLE_S:
                return obs, bounds
            time.sleep(0.1)
        self.fail(
            f"no tree in which all five page elements, a window and the page's document have "
            f"bounds, "
            f"the same for {SETTLE_S}s, within {TREE_DEADLINE_S:.0f}s (last seen: {seen}). "
            "The collector's GetExtents read, the push, or the core's serve is not delivering "
            "the page's tree with bounds. Its named nodes:\n  "
            + "\n  ".join(_named_nodes(last_tree))
        )

    # -- the pixels -----------------------------------------------------------

    def _view_rects(self, bounds, frame):
        surface = bounds["window"][2:]
        ox, oy = place((frame.width, frame.height), surface)
        return {
            key: (x + ox, y + oy, w, h)
            for key, (x, y, w, h) in bounds.items()
        }, (ox, oy)

    def _mismatch_inside(self, frame, rect, colour, limit=5):
        bad = []
        for x, y in rect_pixels(frame, inset(rect, INSET)):
            got = pixel(frame, x, y)
            if got != colour:
                bad.append((x, y, hexc(got)))
                if len(bad) >= limit:
                    break
        return bad

    def _colour_outside(self, frame, rect, colour, limit=5):
        bad = []
        for x, y in ring_pixels(frame, rect, OUTSIDE, RING):
            if pixel(frame, x, y) == colour:
                bad.append((x, y))
                if len(bad) >= limit:
                    break
        return bad

    def _frame_showing_page(self, grant, rects):
        """A capture in which every element is painted where its bounds say (step 1)."""
        deadline = time.monotonic() + 30.0
        problems = ["no frame"]
        while time.monotonic() < deadline:
            try:
                frame = grant.observe()
            except errors.NoSurface:
                time.sleep(0.2)
                continue
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.1))
                continue
            problems = []
            for key, colour in ELEMENTS.items():
                rect = rects[key]
                inside = self._mismatch_inside(frame, rect, colour)
                if inside:
                    problems.append(
                        f"{key}: view rect {rect} should be {hexc(colour)} at least {INSET}px "
                        f"inside, but e.g. {inside}"
                    )
                outside = self._colour_outside(frame, rect, colour)
                if outside:
                    problems.append(
                        f"{key}: {hexc(colour)} found {OUTSIDE}-{OUTSIDE + RING}px outside view "
                        f"rect {rect}, e.g. at {outside}"
                    )
            if not problems:
                return frame
            time.sleep(0.2)
        self.fail(
            "step 1: the page's elements are not painted where their bounds, translated to the "
            "view, say they are:\n  " + "\n  ".join(problems)
        )

    def _await_answer(self, grant, rects):
        """Captures until Charlie's rectangle is the hit colour (step 3's receipt)."""
        target = rects[TARGET]
        deadline = time.monotonic() + ANSWER_DEADLINE_S
        last = None
        while time.monotonic() < deadline:
            try:
                frame = grant.observe()
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.1))
                continue
            last = frame
            if not self._mismatch_inside(frame, target, HIT, limit=1):
                return frame
            time.sleep(0.1)
        sample = self._mismatch_inside(last, target, HIT) if last is not None else "no frame"
        self.fail(
            f"step 3: Charlie never answered: its view rect {target} did not turn {hexc(HIT)} "
            f"within {ANSWER_DEADLINE_S:.0f}s of the click (e.g. {sample}). The click did not "
            "land on the element the node names, or the page did not respond."
        )

    # -- the gate -------------------------------------------------------------

    def test_find_returns_the_element_a_click_on_its_bounds_proves(self):
        core = self.real_core()
        shim_pid, ff_pid, bus_pid = self._spine(core)
        spine = (comm_of(core.pid), comm_of(shim_pid), comm_of(ff_pid), comm_of(bus_pid))
        self.assertEqual(spine[0], "vitrind")
        self.assertTrue(spine[2].startswith("firefox"))

        conn = core.connect()
        grant = whole_realm_grant(conn)

        obs, bounds = self._settled_tree(grant)
        tree = obs.tree

        # The node find returns, and why it is the only candidate: the name
        # alone is ambiguous on this page, and the role decides.
        node = tree.find(*TARGET)
        self.assertIsNotNone(node)
        by_name = tree.find_all(name=TARGET[1])
        self.assertEqual(
            sorted(n.role.name.lower() for n in by_name),
            ["button", "link"],
            "the page names a button and a link 'Charlie'; the tree must carry both, or the "
            "role is not what tells them apart",
        )
        self.assertIsNotNone(node.bounds, "find returned a node with no bounds")
        self.assertEqual(
            (node.bounds.width, node.bounds.height),
            ELEMENT_SIZE,
            "the page's elements are 160x96 CSS px; at scale 1 the node's bounds must be too",
        )
        self.assertEqual(
            bounds["window"][:2],
            (0, 0),
            "the window node's bounds are the surface's buffer origin in window coordinates",
        )

        # Step 1: the bounds, translated, are where the pixels are.
        rects, offset = self._view_rects(bounds, grant.observe())
        before = self._frame_showing_page(grant, rects)
        self.assertEqual((before.width, before.height), (1024, 768))

        # Step 2: click the centre of the node's rectangle.
        tx, ty, tw, th = rects[TARGET]
        cx, cy = tx + tw // 2, ty + th // 2
        grant.pointer.click(cx, cy)

        # Step 3: Charlie, and nothing else on the page, answered.
        after = self._await_answer(grant, rects)
        for key, colour in ELEMENTS.items():
            if key == TARGET:
                continue
            self.assertEqual(
                self._mismatch_inside(after, rects[key], colour),
                [],
                f"step 3: {key} changed after a click on Charlie's bounds; the response must "
                "be Charlie's alone",
            )
        doc = rects["document"]
        stray = []
        for x, y in rect_pixels(after, doc):
            if tx <= x < tx + tw and ty <= y < ty + th:
                continue
            if pixel(after, x, y) != pixel(before, x, y):
                stray.append((x, y))
                if len(stray) >= 5:
                    break
        self.assertEqual(
            stray,
            [],
            f"step 3: pixels inside the document {doc} but outside Charlie's rect "
            f"{rects[TARGET]} changed after the click",
        )

        conn.close()
        core.terminate()

        entries = core.entries()
        allowed = [
            (e.get("input") or {}).get("action")
            for e in entries
            if e["kind"] == "use_decision" and e.get("decision") == "allowed"
        ]
        self.assertIn("button", allowed, "the click was not admitted at the chokepoint")
        self.assertTrue(
            any(
                e["kind"] == "use_decision"
                and e.get("decision") == "allowed"
                and e.get("verb") == "observe"
                for e in entries
            ),
            "the tree and the captures must be admitted at the chokepoint as observe",
        )

        print(
            f"\n[semantic-firefox] spine {spine[0]} -> the C shim (comm {spine[1]!r}, matched "
            f"by inode) -> {spine[2]} (pids {core.pid} -> {shim_pid} -> {ff_pid}); the private "
            f"bus is {spine[3]!r} (pid {bus_pid}), under the shim\n"
            f"[semantic-firefox] tree version {obs.version}, {len(tree)} nodes; "
            f"find{TARGET} -> bounds {bounds[TARGET]} (buffer); window {bounds['window']}; "
            f"view offset {offset}\n"
            f"[semantic-firefox] all five elements painted at their translated bounds; clicked "
            f"({cx}, {cy}); Charlie turned {hexc(HIT)}, the other four and the rest of the "
            f"document {rects['document']} unchanged"
        )

    # -- P2.2.6: a grant that names Charlie's node --------------------------

    def _observe(self, grant):
        """One capture, waiting out the startup and rate-limit answers."""
        deadline = time.monotonic() + 30.0
        while time.monotonic() < deadline:
            try:
                return grant.observe()
            except errors.NoSurface:
                time.sleep(0.2)
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.1))
        self.fail("no capture within 30s")

    def test_a_node_grant_sees_and_reaches_only_its_element(self):
        """P2.2.6 (#161) on the real chain: a second grant, naming Charlie's
        node, beside the whole-realm grant that watches what it does.

        1. **Its tree is Charlie's subtree**, rooted at the node it names; no
           other page element is in it.
        2. **Its capture, per pixel:** the whole 1024x768 view, every pixel
           inside the subtree's rectangles (its nodes' bounds translated by
           the placement, as step 1 of the gate above translates them) the
           whole-realm capture's, and every other pixel black. A frame the
           core finds the tree does not yet describe is black throughout;
           the gate waits for one that is not.
        3. **A click on Alpha is refused `not_granted`**, at the SDK's
           barrier, and nothing reaches the page: Alpha does not turn #ff00ff.
        4. **A click on Charlie is delivered**, by the same receipt: Charlie
           turns #ff00ff. The page handles clicks in order, so Alpha's
           colour in that same frame says the refused click never arrived
           before the admitted one, not only that it had not arrived yet.

        **Watched failing is owed**, not done: no breakage of this test has
        been made and watched red yet, so this docstring cites none.
        """
        import vitrin_os

        core = self.real_core()
        self._spine(core)
        conn = core.connect()
        whole = whole_realm_grant(conn)
        obs, bounds = self._settled_tree(whole)
        node = obs.tree.find(*TARGET)
        self.assertIsNotNone(node)
        rects, (ox, oy) = self._view_rects(bounds, self._observe(whole))
        before = self._frame_showing_page(whole, rects)
        surface = (ox, oy, bounds["window"][2], bounds["window"][3])

        scoped = conn.request_grant(
            realm="realm-0",
            resource=f"node:{node.id}",
            verbs=vitrin_os.Verb.OBSERVE | vitrin_os.Verb.ACTUATE_POINTER,
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        ).await_consent()

        # 1. The tree.
        sub = scoped.observe_tree().tree
        self.assertIsNotNone(sub.root, "Charlie's node is gone from the view's tree")
        self.assertEqual(sub.root.id, node.id)
        seen = {(n.role.name.lower(), n.name) for n in sub}
        for other in ELEMENTS:
            if other != TARGET:
                self.assertNotIn(other, seen, f"{other} is outside Charlie's subtree")

        # 2. The capture, per pixel, against the subtree's own rectangles.
        def clip(x, y, w, h):
            sx, sy, sw, sh = surface
            x0, y0 = max(x + ox, sx, 0), max(y + oy, sy, 0)
            x1 = min(x + ox + w, sx + sw, before.width)
            y1 = min(y + oy + h, sy + sh, before.height)
            return (x0, y0, x1, y1) if x1 > x0 and y1 > y0 else None

        kept = [r for n in sub if n.bounds is not None
                for r in [clip(n.bounds.x, n.bounds.y, n.bounds.width, n.bounds.height)] if r]
        self.assertTrue(kept, "Charlie's subtree has no bounds inside the surface")

        def inside(x, y):
            return any(x0 <= x < x1 and y0 <= y < y1 for x0, y0, x1, y1 in kept)

        deadline = time.monotonic() + 30.0
        while True:
            frame = self._observe(scoped)
            tx, ty, tw, th = rects[TARGET]
            if pixel(frame, tx + tw // 2, ty + th // 2) != (0, 0, 0):
                break
            self.assertLess(time.monotonic(), deadline, "every node-scoped capture was black")
            time.sleep(0.2)
        reference = self._observe(whole)
        self.assertEqual((frame.width, frame.height), (reference.width, reference.height))
        wrong = []
        for y in range(frame.height):
            for x in range(frame.width):
                got = pixel(frame, x, y)
                want = pixel(reference, x, y) if inside(x, y) else (0, 0, 0)
                if got != want:
                    wrong.append((x, y, hexc(got), hexc(want)))
                    if len(wrong) >= 5:
                        break
            if len(wrong) >= 5:
                break
        self.assertEqual(wrong, [], f"pixels of the node-scoped capture that are wrong; kept {kept}")

        # 3. Alpha, outside the node: refused, and the page never sees it.
        alpha = ("button", "Alpha")
        ax, ay, aw, ah = rects[alpha]
        with self.assertRaises(errors.NotGranted):
            scoped.pointer.click(ax + aw // 2, ay + ah // 2)

        # 4. Charlie, inside it: delivered, and the receipt is in order.
        tx, ty, tw, th = rects[TARGET]
        scoped.pointer.click(tx + tw // 2, ty + th // 2)
        after = self._await_answer(whole, rects)
        for key, colour in ELEMENTS.items():
            if key != TARGET:
                self.assertEqual(
                    self._mismatch_inside(after, rects[key], colour),
                    [],
                    f"{key} changed: a click the node grant was refused reached the page",
                )

        conn.close()
        core.terminate()
        refused = [
            e for e in core.entries()
            if e["kind"] == "use_decision" and e.get("decision") != "allowed"
            and e.get("verb") == "actuate_pointer"
        ]
        self.assertTrue(refused, "the chokepoint journaled no refused pointer use")
        print(
            f"\n[semantic-firefox] node:{node.id} ({TARGET}): subtree of {len(sub)} node(s), "
            f"kept {kept}; Alpha's click refused not_granted and never painted; Charlie's "
            f"click delivered and painted {hexc(HIT)}"
        )


if __name__ == "__main__":
    unittest.main()
