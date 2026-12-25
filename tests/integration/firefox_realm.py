# SPDX-License-Identifier: Apache-2.0
"""A realm running the pinned Firefox on a page, for the E2.2 gates.

Shared by ★P2.2.7 (`test_real_semantic_delta_size.py`) and ★P2.2.8
(`test_real_node_stability.py`), and booted by P2.7.5's prompt count
(`test_real_egress_prompts.py`). Both drive shipped `vitrind` + the real C
shim + the pinned Firefox ESR through a page under
`shim/tests/firefox/pages/`, and both need the same boot, the same spine
check and the same way of turning a node into a point an agent can click.
The boot and the spine are `test_real_semantic_firefox.py`'s (★P2.1.9),
restated here for a page given by URL; that gate keeps its own copy and is
not changed by this module.

Skip-or-fail policy, test_real_firefox.py's, unchanged:

- `VITRIN_SKIP_FIREFOX_GATE=1` -> skip (the explicit opt-out).
- `VITRIN_C_SHIM_BIN` unset -> skip.
- `VITRIN_C_SHIM_BIN` set but not an executable -> fail.
- `VITRIN_C_SHIM_BIN` set and the pinned Firefox absent -> **fail**.

The pages are opened as `file://` URLs, bound read-only into the realm.
The plan's wording for ★P2.2.7 is "served from a local static server", and
the reason it gives is reproducibility: never the live web. A server on the
host is not reachable from inside a realm at all (its network namespace
holds only `lo`, which `test_real_confinement.py`'s `RealConfinementNetns`
asserts), and a file the realm reads from a read-only bind is as pinned as
a file a server sends. So the corpus is served by the browser's own file
loader, from this checkout.
"""

from __future__ import annotations

import hashlib
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time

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
)

from vitrin_os import errors  # noqa: E402  (needs PYTHONPATH, which run.sh sets)

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
FF_DIR = REPO_ROOT / "shim" / "tests" / "firefox"
PAGES = FF_DIR / "pages"
PROFILE_TEMPLATE = FF_DIR / "profile.user.js"

#: The realm view: test_real_firefox.py's size.
REALM_SIZE = "1024x768"
VIEW = (1024, 768)

#: Rows the core keeps above the client: the trusted band's
#: (`consent::TRUST_BAND_HEIGHT`) and no status strip
#: (test_real_semantic_firefox.py says why it is a constant here).
RESERVED_ROWS = 8

#: Boot attempts; only a `helper_timeout` refusal is retried.
BOOTS = 5

#: Firefox on software WebRender takes seconds to first paint.
FIRST_TREE_S = 120.0

#: The environment test_real_firefox.py gives Firefox.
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

#: test_real_semantic_firefox.py's preference: the unprivileged-namespace
#: warning bar would push the page down after it has laid out.
GATE_PREFS = ('user_pref("security.sandbox.warn_unprivileged_namespaces", false);\n',)


def trunc_half(n: int) -> int:
    """`n / 2` truncated toward zero, as `layout::place`'s i64 division is."""
    return n // 2 if n >= 0 else -((-n) // 2)


def place(view: tuple[int, int], surface: tuple[int, int]) -> tuple[int, int]:
    """Where a surface's top-left lands in the view (`ViewGeometry::place`)."""
    usable_h = view[1] - RESERVED_ROWS
    return (
        trunc_half(view[0] - surface[0]),
        trunc_half(usable_h - surface[1]) + RESERVED_ROWS,
    )


def text_of(tree, prefix: str) -> str | None:
    """The first node value or name in `tree` that starts with `prefix`.

    The pages write their markers and receipts as a paragraph's text, which
    the normalizer carries as the paragraph's `value`.
    """
    for node in tree:
        for s in (node.value, node.name):
            if s and s.startswith(prefix):
                return s
    return None


def signature(tree) -> str:
    """A digest of everything a tree says, to tell "changed" from "the same"."""
    h = hashlib.sha256()
    for node in sorted(tree, key=lambda n: n.id):
        b = node.bounds
        h.update(
            repr(
                (
                    node.id,
                    int(node.role),
                    sorted(int(s) for s in node.states),
                    None if b is None else (b.x, b.y, b.width, b.height),
                    node.children,
                    node.name,
                    node.description,
                    node.value,
                )
            ).encode()
        )
    return h.hexdigest()


class FirefoxRealm(IntegrationTest):
    """Boot the real chain on a page and drive it as an agent would."""

    #: The test's own ceiling, replacing the harness's 90 s.
    ALARM_S = 300

    def setUp(self) -> None:
        super().setUp()
        signal.alarm(0)
        signal.alarm(self.ALARM_S)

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
        self.work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-ffrealm-"))
        self.addCleanup(shutil.rmtree, self.work, ignore_errors=True)
        self._boots = 0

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

    def launch(self, url: str) -> tuple[str, list[str], tuple[str, ...]]:
        """The realm's app as (command, args, binds beside the page's own).

        Firefox itself. `test_real_a11y_confinement.py` puts a small program
        in front of it, to run probes beside the browser in one realm.
        """
        firefox = str(pathlib.Path(self.firefox_bin).resolve())
        return firefox, ["--profile", IN_REALM_HOME, "--no-remote", url], ()

    def boot(
        self,
        page: pathlib.Path,
        suffix: str = "",
        landlock: str | None = None,
        prefs: tuple[str, ...] = (),
        **options: object,
    ):
        """A core whose realm runs Firefox on `page` (a file under PAGES).

        `prefs` are lines after the template's, where the last one to name a
        preference wins; `options` go to the core as they are.
        """
        self._boots += 1
        rt = self.work / f"rt{self._boots}"
        rt.mkdir()
        profile = rt / "data" / "vitrin" / "realms" / "realm-0"
        profile.mkdir(parents=True)
        for part in (rt / "data", rt / "data" / "vitrin", profile.parent, profile):
            part.chmod(0o700)
        (profile / "user.js").write_text(PROFILE_TEMPLATE.read_text() + "".join(GATE_PREFS + prefs))
        env = dict(BASE_ENV)
        command, args, binds = self.launch(page.resolve().as_uri() + suffix)
        for attempt in range(1, BOOTS + 1):
            try:
                return self.core(
                    size=REALM_SIZE,
                    shim=str(self.shim_bin),
                    command=command,
                    args=args,
                    env_allow=tuple(env),
                    extra_env=env,
                    binds=(str(page.resolve().parent), *binds),
                    landlock=landlock,
                    runtime_dir=str(rt),
                    log_file=str(self.work / f"core{self._boots}.log"),
                    **options,
                )
            except CoreFailed as e:
                if "helper_timeout" not in str(e) or attempt == BOOTS:
                    raise
                print(f"firefox-realm: helper_timeout, boot {attempt} of {BOOTS}",
                      file=sys.stderr, flush=True)
                time.sleep(2.0 * attempt)

    def spine(self, core):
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
        self.assertIsNotNone(bus_pid, "the C shim spawned no dbus-daemon for its private bus")
        return (comm_of(core.pid), comm_of(shim_pid), comm_of(ff_pid), comm_of(bus_pid))

    # -- observing --------------------------------------------------------------

    def observe(self, grant, deadline: float):
        """One `observe_tree`, riding out `NoSurface` and `RateLimited`."""
        while True:
            try:
                return grant.observe_tree()
            except errors.NoSurface:
                pass
            except errors.RateLimited as rl:
                time.sleep(max(rl.retry_after_ms / 1000.0, 0.05))
                continue
            if time.monotonic() > deadline:
                self.fail("the view never had a surface to observe")
            time.sleep(0.2)

    def settle(self, grant, ready, quiet_s: float, timeout_s: float, what: str):
        """Observe with `grant` until `ready(tree)` holds and the tree has not
        changed for `quiet_s`; return that observation.

        A step is over when the page has said so (its marker) and the tree
        has stopped moving: Firefox fires its accessibility events after the
        DOM task that caused them, and the collector re-reads bounds late
        (a11y.h, LATE RE-READ), so the first tree that carries the marker is
        not necessarily the last one the step makes.
        """
        deadline = time.monotonic() + timeout_s
        last_sig, since, seen = None, 0.0, "no tree"
        while True:
            obs = self.observe(grant, deadline)
            now = time.monotonic()
            seen = f"version {obs.version}, {len(obs.tree)} nodes"
            if ready(obs.tree):
                sig = signature(obs.tree)
                if sig != last_sig:
                    last_sig, since = sig, now
                elif now - since >= quiet_s:
                    return obs
            else:
                last_sig = None
            if now > deadline:
                self.fail(f"{what}: not reached within {timeout_s:.0f}s (last seen: {seen})")
            time.sleep(0.1)

    # -- acting -------------------------------------------------------------------

    def view_point(self, tree, node) -> tuple[int, int]:
        """The view point at the centre of `node`'s bounds.

        Bounds are in the surface's buffer coordinates; the window node's own
        bounds give the surface's size, and `place` puts it in the view.
        """
        windows = [n for n in tree.find_all("window") if n.bounds is not None]
        self.assertTrue(windows, "the tree has no window node with bounds")
        w = windows[0].bounds
        ox, oy = place(VIEW, (w.width, w.height))
        b = node.bounds
        self.assertIsNotNone(b, f"{node!r} has no bounds to click")
        x, y = b.x + b.width // 2, b.y + b.height // 2
        self.assertTrue(
            0 <= x < w.width and 0 <= y < w.height,
            f"{node!r}'s centre ({x}, {y}) is outside the surface {w.width}x{w.height}",
        )
        return x + ox, y + oy

    def click(self, grant, tree, node) -> None:
        grant.pointer.click(*self.view_point(tree, node))
