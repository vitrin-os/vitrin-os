# SPDX-License-Identifier: Apache-2.0
"""★P2.5.5, M2.4's native half: an agent fills a native app's form by its tree.

Shipped `vitrind` + the shipped C shim + the real `examples/native-demo`
binary (egui, describing itself through `vitrin_semantic_surface_v1`), driven
by the real Python SDK over a real socket. The form has three text fields
(Name, Email, City) and a Submit button. The agent fills it **only** with
`Tree.find(role, name)` and node-addressed acts under `expected_epoch`:
`click(node.id)` to focus a field, `type_into(node.id, text)` to fill it,
`click(node.id)` on Submit. Nothing on its path names a pixel.

# What is asserted, each on its own line

1. **The bridge is off.** The realm's shim runs with `VITRIN_SHIM_A11Y=off`
   (passed through `env_allow`), and its ledger says `a11y-bridge: off`:
   no private bus, no AT-SPI2 collector, nothing that could have produced a
   tree but the app.
2. **The served tree is the app's.** Before any `find`, the first tree the
   core serves has a window root and more than one node: a run whose app
   never set a tree is red here, not later at a lookup.
3. **`find` reaches every control** by role and accessible name: three
   `text_input`s and one `button`. A name the app got wrong is red here, not
   at the act that would have followed it.
4. **Every act is performed and has its effect in the tree.** A click on a
   field makes it the focused node; `type_into` on it makes its value the
   text typed. A `stale` answer is the agent's to handle (re-observe, find
   afresh, act again), at most STALE_RETRIES times per act, as PRD Doc 2 §18
   writes it. A `rate_limited` answer, to an act or an observation, is waited
   out for as long as the core says, within the same SETTLE_S deadline; a use
   refused for any other reason fails.
5. **The app saw the form submitted with those values.** Its own receipt
   (`SUBMITTED name=... email=... city=...` on its stdout, in the realm's
   log) carries exactly the text typed, and its tree shows the
   "Submitted: ..." label.
6. **No bridge-sourced node reached the served tree** (the core's count).
   The shim names each tree's producer with `set_tree_source` beside its
   `push_tree`; the core counts what it latched by producer, and the flight
   recorder's `tree_sources` entry, written when the realm ends, must show
   `bridge_trees=0 bridge_nodes=0 unstated_trees=0` and native trees and
   nodes above zero. This is the plan's second proof, on purpose: the P1.9.8
   lesson is that a switch being set is a wiring claim, and the count is the
   discriminating one.
7. **The agent's path names no pixel** (`test_the_agent_path_names_no_pixel`):
   its source, every function in this file whose name starts `agent_`, is
   parsed and holds no pointer, keyboard or text facet, no bounds, no frame
   bytes, and calls only `observe` and `actuate` on a grant.

# Watched failing before it was cited (D12 item 4)

Measured 2026-12-19 (Ubuntu 24.04 container, 7.0.0-48-generic, the
j-1217-66 realm recipe), each breakage red on the assertion meant for it:

1. the app's `set_tree` call removed (`push_tree` never sent): 2, the served
   tree has no nodes;
2. the Email field's accessible name corrupted in the app's conversion: 3,
   `find(role="text_input", name="Email")` returns nothing, and no act was
   sent;
3. `VITRIN_SHIM_A11Y` left out of the realm's environment: 1, the ledger
   says `a11y-bridge: on`;
4. the shim naming every tree `bridge`: 6, `bridge_nodes` above zero;
5. the app's receipt recording the email field as the city: 5, the receipt
   names another city than the one typed;
6. the app dropping typed text: 4, the field's value never becomes the text;
7. one `grant.pointer.click(10, 10)` added to `agent_fill_form`: 7.

# What this does not claim

* Not that egui's AccessKit output is complete for every widget: the demo
  uses labels, text fields and a button, and `examples/native-demo/README.md`
  names the conversion's limits.
* Not toolkit independence: one toolkit, one app. The conformance page and
  `shim/tests/native_tree_minimal.c` (P2.5.6) are the second producer.
* Not the reverse proof that the bridge, when on, is suppressed for a native
  app: that is the shim's arbiter (P2.5.2), held by its own acceptance test.
"""

from __future__ import annotations

import ast
import os
import pathlib
import re
import shutil
import tempfile
import time
import unittest

from harness import (
    IntegrationTest,
    REPO,
    capture_when_ready,
    require_binaries,
    whole_realm_grant,
)

require_binaries()

from vitrin_os import RateLimited, StaleEpoch, click, type_into  # noqa: E402  (PYTHONPATH from run.sh)

#: The realm view size. The demo lays its form out in whatever it is given.
REALM_SIZE = "640x480"

#: The headless/software-render selectors the shim's wlroots backend needs.
WLR_ENV = {
    "WLR_BACKENDS": "headless",
    "WLR_RENDERER": "pixman",
    "WLR_RENDERER_ALLOW_SOFTWARE": "1",
    "WLR_LIBINPUT_NO_DEVICES": "1",
}

#: The bridge switch (shim/include/server.h, `a11y_off`). Passed to the shim
#: through `env_allow`, which is how a realm's shim is given anything.
BRIDGE_OFF = {"VITRIN_SHIM_A11Y": "off"}

#: What the agent types, field by field. A space and an `@` on purpose: the
#: receipt escapes the one and the keymap must carry the other.
FORM = (("Name", "Ada Lovelace"), ("Email", "ada@example.org"), ("City", "London"))

#: How many `stale` answers one act may meet before the agent gives up.
STALE_RETRIES = 5

#: How long one change may take to reach the served tree.
SETTLE_S = 15.0

#: How long the app takes to put its first tree in front of the core.
FIRST_TREE_S = 30.0


def _rmtree(path: pathlib.Path) -> None:
    shutil.rmtree(path, ignore_errors=True)


def _native_demo() -> pathlib.Path | None:
    named = os.environ.get("VITRIN_NATIVE_DEMO_BIN")
    if named:
        return pathlib.Path(named)
    built = REPO / "examples" / "native-demo" / "target" / "release" / "vitrin-native-demo"
    return built if built.is_file() else None


def _live(core, log: pathlib.Path) -> str:
    """The realm's lines so far: its own log when confined, else the core's.

    Read through fresh handles while everything still runs (harness.py's
    `output()` says why a shared handle is never seeked); `output()` itself
    answers only after the core has exited."""
    text = core.realm_output()
    try:
        text += log.read_text(errors="replace")
    except OSError:
        pass
    return text


class AgentGaveUp(AssertionError):
    """The agent's own refusal to go on: what it waited for never came."""


# ---- the agent: find(role, name) and node acts, nothing else ---------------
#
# Every function below whose name starts `agent_` is the agent's path, and
# `test_the_agent_path_names_no_pixel` parses them. They take a grant and
# return trees; they never read a frame's bytes, a node's bounds, or a facet.


def agent_paced(use, deadline, what):
    """One use of the grant. `rate_limited` is the core's answer to an agent
    that asks too fast, not a failure: wait as long as the core said, then
    make the same use again, never past ``deadline``. Only the refused use is
    repeated, so a tree read refused after its capture was served does not
    spend another capture's token."""
    while True:
        try:
            return use()
        except RateLimited as limited:
            wait_s = limited.retry_after_ms / 1000.0
            if time.monotonic() + wait_s > deadline:
                raise AgentGaveUp(f"{what}: still rate limited at the deadline") from limited
            time.sleep(wait_s)


def agent_wait(grant, holds, what):
    """Observe until ``holds(tree)`` is true; return that observation.

    One look is two uses of the grant's rate: the capture, and the tree, which
    the SDK asks for when ``obs.tree`` is first read."""
    deadline = time.monotonic() + SETTLE_S
    while True:
        obs = agent_paced(grant.observe, deadline, what)
        if holds(agent_paced(lambda: obs.tree, deadline, what)):
            return obs
        if time.monotonic() > deadline:
            raise AgentGaveUp(f"{what}: not in the served tree after {SETTLE_S}s")
        time.sleep(0.05)


def agent_act(grant, role, name, make, done, what, stales):
    """Find the node by role and name, act on it at the epoch it was found
    in, and observe until ``done(tree)``. A `stale` answer is the agent's
    to handle: observe again, find afresh, act again."""
    for _ in range(STALE_RETRIES + 1):
        obs = agent_wait(grant, lambda t: t.find(role=role, name=name) is not None, what)
        node = obs.tree.find(role=role, name=name)
        try:
            agent_paced(
                lambda: grant.actuate(make(node.id), expected_epoch=obs.epoch),
                time.monotonic() + SETTLE_S,
                what,
            )
        except StaleEpoch:
            stales.append(what)
            continue
        return agent_wait(grant, done, what)
    raise AgentGaveUp(f"{what}: stale {STALE_RETRIES + 1} times in a row")


def agent_fill_form(grant, form, stales):
    """Fill every field, then submit. Returns the last observation."""

    def focused(name):
        return lambda t: agent_is_focused(t.find(role="text_input", name=name))

    def holds_text(name, text):
        return lambda t: agent_value(t.find(role="text_input", name=name)) == text

    for name, text in form:
        agent_act(grant, "text_input", name, click, focused(name), f"focus {name}", stales)
        agent_act(
            grant,
            "text_input",
            name,
            lambda node_id, text=text: type_into(node_id, text),
            holds_text(name, text),
            f"type into {name}",
            stales,
        )
    receipt = "Submitted: " + ", ".join(text for _, text in form)
    return agent_act(
        grant,
        "button",
        "Submit",
        click,
        lambda t: t.find(role="label", name=receipt) is not None,
        "submit",
        stales,
    )


def agent_is_focused(node):
    return node is not None and any(state.name == "FOCUSED" for state in node.states)


def agent_value(node):
    return None if node is None else node.value


# ---- the gate ---------------------------------------------------------------


class NativeRealm(IntegrationTest):
    """shipped vitrind -> shipped vitrin-shim -> native-demo -> SDK, for this gate
    and P2.5.7's (`test_real_native_rows.py`)."""

    def setUp(self) -> None:
        super().setUp()
        if os.environ.get("VITRIN_SKIP_REAL_APP") == "1":
            self.skipTest("VITRIN_SKIP_REAL_APP=1 (shared real-app-ladder opt-out)")
        shim = os.environ.get("VITRIN_C_SHIM_BIN")
        if not shim:
            self.skipTest(
                "VITRIN_C_SHIM_BIN is unset: no built C shim to run the real chain against. "
                "CI sets it."
            )
        self.shim_bin = pathlib.Path(shim)
        if not (self.shim_bin.is_file() and os.access(self.shim_bin, os.X_OK)):
            self.fail(f"VITRIN_C_SHIM_BIN={shim} does not name an executable C shim")
        app = _native_demo()
        if app is None or not (app.is_file() and os.access(app, os.X_OK)):
            # VITRIN_C_SHIM_BIN is set, so a real run was asked for: a missing
            # app is a build step that did not run, never a reason to skip.
            self.fail(
                "no native-demo binary: build it with `cargo build --release --locked "
                "--manifest-path examples/native-demo/Cargo.toml`, or name one with "
                "VITRIN_NATIVE_DEMO_BIN. VITRIN_C_SHIM_BIN is set, so this gate does not skip."
            )
        self.app_bin = str(app.resolve())
        self.work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-native-"))
        self.addCleanup(_rmtree, self.work)

    def boot(self, *args: str):
        env = dict(WLR_ENV)
        env.update(BRIDGE_OFF)
        return self.core(
            size=REALM_SIZE,
            shim=str(self.shim_bin),
            command=self.app_bin,
            args=list(args),
            env_allow=tuple(env),
            extra_env=env,
            log_file=str(self.work / "core.log"),
        )


class RealNativeTree(NativeRealm):
    """★P2.5.5: the agent, the form, and what each of them says happened."""

    def test_the_agent_fills_the_form_by_find_and_node_acts_alone(self):
        core = self.boot()
        conn = core.connect()
        grant = whole_realm_grant(conn)

        # 1. The bridge is off, by the shim's own record.
        deadline = time.monotonic() + FIRST_TREE_S
        log = self.work / "core.log"
        while "a11y-bridge: " not in _live(core, log) and time.monotonic() < deadline:
            time.sleep(0.1)
        bridge = re.findall(r"a11y-bridge: (\w+)", _live(core, log))
        self.assertEqual(
            bridge,
            ["off"],
            "assertion 1: the shim's ledger must say `a11y-bridge: off` exactly once; "
            f"it said {bridge} (VITRIN_SHIM_A11Y did not reach the shim?)",
        )

        # 2. The served tree is the app's: a window root and its controls.
        #    The bridge line above is written before the app maps its window,
        #    and until its first frame the core answers `observe` with
        #    NoSurface; capture_when_ready waits that race out first.
        deadline = time.monotonic() + FIRST_TREE_S
        capture_when_ready(grant, timeout=FIRST_TREE_S)
        while True:
            tree = grant.observe().tree
            if len(tree) > 1 or time.monotonic() > deadline:
                break
            time.sleep(0.1)
        self.assertGreater(
            len(tree),
            1,
            f"assertion 2: the served tree has {len(tree)} node(s) after {FIRST_TREE_S}s: "
            "the app's tree never reached the core",
        )
        self.assertEqual(tree.root.role.name, "WINDOW", f"assertion 2: root is {tree.root}")

        # 3. find reaches every control by role and name, before any act.
        for role, name in [("text_input", n) for n, _ in FORM] + [("button", "Submit")]:
            self.assertIsNotNone(
                tree.find(role=role, name=name),
                f"assertion 3: find(role={role!r}, name={name!r}) found nothing in "
                f"{[(n.role.name, n.name) for n in tree]}",
            )

        # 4. Every act is performed and has its effect in the tree.
        stales: list[str] = []
        try:
            obs = agent_fill_form(grant, FORM, stales)
        except AgentGaveUp as gave_up:
            self.fail(f"assertion 4: {gave_up}")
        for name, text in FORM:
            self.assertEqual(
                obs.tree.find(role="text_input", name=name).value,
                text,
                f"assertion 4: {name} holds another value after submit",
            )

        # 5. The app's own receipt: exactly what was typed.
        want = "SUBMITTED " + " ".join(
            f"{name.lower()}={text.replace(' ', chr(92) + 's')}" for name, text in FORM
        )
        deadline = time.monotonic() + SETTLE_S
        while "SUBMITTED " not in _live(core, log) and time.monotonic() < deadline:
            time.sleep(0.1)
        got = [ln.strip() for ln in _live(core, log).splitlines() if "SUBMITTED " in ln]
        self.assertEqual(
            [ln[ln.index("SUBMITTED ") :] for ln in got],
            [want],
            "assertion 5: the app's receipt is not the form the agent filled",
        )

        # 6. The core's count, written when the realm ends.
        conn.close()
        core.terminate()
        counts = [e for e in core.entries() if e["kind"] == "tree_sources"]
        self.assertEqual(len(counts), 1, f"assertion 6: {len(counts)} tree_sources entries")
        c = counts[0]
        self.assertEqual(
            (c["bridge_trees"], c["bridge_nodes"], c["unstated_trees"]),
            (0, 0, 0),
            f"assertion 6: a tree not named native reached the served tree: {c}",
        )
        self.assertGreater(c["native_trees"], 0, f"assertion 6: {c}")
        self.assertGreater(c["native_nodes"], 0, f"assertion 6: {c}")
        print(
            f"native-tree: form filled by find + node acts; {len(stales)} stale answer(s) "
            f"({', '.join(stales) or 'none'}); core counted {c['native_trees']} native "
            f"tree(s), {c['native_nodes']} node(s), 0 from the bridge"
        )

    def test_the_agent_path_names_no_pixel(self):
        """7. The agent's path, parsed: no pixel, no facet, only observe and actuate."""
        source = pathlib.Path(__file__).read_text()
        module = ast.parse(source)
        agent = [
            n
            for n in module.body
            if isinstance(n, ast.FunctionDef) and n.name.startswith("agent_")
        ]
        self.assertGreaterEqual(len(agent), 5, "assertion 7: the agent's functions are gone")
        forbidden = {
            "pointer", "keyboard", "text", "bounds", "raw", "to_png", "x", "y",
            "width", "height", "move", "motion", "button", "key", "scroll",
        }
        grant_calls = set()
        for fn in agent:
            for node in ast.walk(fn):
                if isinstance(node, ast.Attribute):
                    self.assertNotIn(
                        node.attr,
                        forbidden,
                        f"assertion 7: {fn.name} reads .{node.attr} (line {node.lineno})",
                    )
                    if isinstance(node.value, ast.Name) and node.value.id == "grant":
                        grant_calls.add(node.attr)
        self.assertEqual(
            grant_calls, {"observe", "actuate"}, "assertion 7: the agent uses another grant call"
        )


if __name__ == "__main__":
    unittest.main()
