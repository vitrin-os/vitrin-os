# SPDX-License-Identifier: Apache-2.0
"""P2.6.10 (issue #194): on the core-drawn grants panel a human sees every live
grant and everything handed over under one, and revokes **one** grant while the
others stay in force. No mock on any seam.

This drives `target/debug/vitrind` over a real Unix socket, with two real
`vitrin-shim`s and a real `click-target` in each realm. The panel is raised by
the configured chord on the `physical-input-injector` channel, through the same
`input::physical_key` a keyboard goes through, and driven on the
`consent-injector` channel's `navigate` and `confirm`, which land in the same
`ConsentGrab` queue a keystroke does.

# "Three designations across two realms", and why two realms are real here

The plan row this gate comes from asks for "three designations across two
realms". The issue that carries it observed that `MAX_REALMS` was 1, so that a
run could hold only one realm, and asked for the question to be settled here
rather than left for a reader to reconcile.

It is settled by the code: `crates/vitrin-core/src/realm.rs` has
`MAX_REALMS = 16` since WS-E.1.2, so the row is taken literally. This run has
**two realms and one principal**: two grants and two designations over
`realm-0`, one grant and one designation over `second`. The other reading (one
realm, two principals) is not used, and nothing here is an argument about it:
the panel lists every live grant in the session, whoever holds it and whatever
realm it is over.

One connection holds all three grants. So what the revoke below is shown to
separate is one *grant* from another, and not one connection or one agent.

# What it proves

1. **Enumeration.** The panel lists the three grants, each followed by the file
   designated under it, and nothing else. Nothing is selected when it opens. The
   chord is pressed while the third picker is still up, so it also shows that a
   card does not swallow the chord and that the panel comes next.
2. **One revoke is one grant.** After the middle grant is revoked, its very next
   `request_file` is refused at the chokepoint with `revoked`, and the other two
   grants are each admitted: a picker goes up and a descriptor arrives.
3. **The residue is real and is shown.** The file handed over under the revoked
   grant is still readable through the descriptor the agent holds, and the panel
   still lists it, now behind no grant.
4. **The journal has all of it.** One `grant_revoked`, `scope=grant`,
   `cause=operator`, naming that grant; and a `designation_settled` for each file
   with the `(st_dev, st_ino)` recorded when the file was created.

# What it does not prove

- **That a human can read the card.** The channel reports rows and geometry,
  never text. `crates/vitrin-core/tests/golden/grants_card.txt` and the
  renderer's own tests hold the wording, the residue sentence included.
- **That the chord is heard through a real input grab, and not through the
  lock.** A headless core stacks neither gate. The nested stack's order test
  does (`backend/winit.rs`).

It is a property gate for issue #194 and not a milestone gate, on
`test_real_powerbox.py`'s terms; it skips and fails under the same policy.
"""

from __future__ import annotations

import os
import pathlib
import shutil
import tempfile
import time

from harness import DEMO_IDENTITY, CoreFailed, IntegrationTest, require_binaries, shims_of
from test_real_powerbox import WLR_ENV, _Ask, _require_shim, _resolve_sibling

require_binaries()

import vitrin_os  # noqa: E402  (needs PYTHONPATH, which run.sh sets)
from vitrin_os import errors, messages  # noqa: E402

SECOND = "second"

#: Tall enough for the panel's card, so `describe` can say it is on screen.
REALM_SIZE = "720x800"


class RealGrantsPanel(IntegrationTest):
    """Issue #194's mock-free gate."""

    #: One file per grant, in the order the picker lists them (raw bytes).
    FILES = (
        (b"alpha.txt", b"ALPHA-0\n"),
        (b"beta.txt", b"BETA-CONTENT-1\n"),
        (b"gamma.txt", b"GAMMA-CONTENT-22\n"),
    )

    def setUp(self) -> None:
        super().setUp()
        self.shim_bin = _require_shim(self)
        app = _resolve_sibling(self.shim_bin, "click-target", "VITRIN_CLICK_TARGET_APP")
        if app is None:
            self.fail("no click-target beside the C shim; rebuild the shim")
        self.app_bin = str(pathlib.Path(app).resolve())
        self.work = pathlib.Path(tempfile.mkdtemp(prefix="vitrin-grants-panel-"))
        self.addCleanup(shutil.rmtree, self.work, True)
        self.root = self.work / "docs"
        self.root.mkdir()
        #: Taken when each file is created, so nothing below re-resolves a path.
        self.inode_of: dict[bytes, tuple[int, int]] = {}
        for name, body in self.FILES:
            path = self.root / os.fsdecode(name)
            path.write_bytes(body)
            st = path.stat()
            self.inode_of[name] = (st.st_dev, st.st_ino)

    def real_core(self):
        try:
            return self.core(
                consent="interactive",
                size=REALM_SIZE,
                shim=str(self.shim_bin),
                command=self.app_bin,
                args=["--run-ms", "120000"],
                realms=(SECOND,),
                env_allow=tuple(WLR_ENV),
                extra_env=WLR_ENV,
                log_file=str(self.work / "core.log"),
                consent_injector=True,
                physical_input=True,
                picker_root=str(self.root),
            )
        except CoreFailed as exc:
            self.fail(
                "the core refused to start. It must be built with the consent and physical "
                f"input injectors, as tests/integration/run.sh builds it.\n{exc}"
            )

    def _await(self, read, want, what: str, timeout: float = 10.0):
        """Poll `read` until `want` holds for what it returns.

        A poll because `navigate`, `confirm` and the chord are acknowledged when
        they are queued and applied at the end of that dispatch round.
        """
        deadline = time.monotonic() + timeout
        seen = None
        while time.monotonic() < deadline:
            seen = read()
            if want(seen):
                return seen
            time.sleep(0.03)
        self.fail(f"{what}; last seen: {seen!r}")

    def _petition(self, conn, injector, realm: str):
        grant = conn.request_grant(
            realm=realm,
            verbs=("designate.file",),
            persistence=vitrin_os.Persistence.WHILE_RUNNING,
        )
        petition, token = injector.await_raised()
        self.assertEqual(injector.decide(token, "allow-while-running"), "queued")
        injector.await_lowered(petition)
        grant.await_consent()
        return grant

    def _designate(self, conn, grant, injector, row: int, while_up=None):
        """One ask, answered by choosing row `row` of the picker."""
        ask = _Ask(conn, grant)
        injector.await_picker(timeout=20.0)
        injector.navigate("first")
        for _ in range(row):
            injector.navigate("down")
        self._await(
            injector.picker,
            lambda snap: snap["cursor"] == row,
            f"the picker never reached row {row}",
        )
        if while_up is not None:
            while_up()
            self.assertEqual(injector.grants_panel()["state"], "none")
            self.assertEqual(injector.picker()["state"], "shown", "the chord took the picker down")
        self.assertEqual(injector.confirm(), "queued")
        event = ask.result(self)
        self.assertIsInstance(event, messages.DesignatedEvent, f"no descriptor: {event!r}")
        self.addCleanup(os.close, event.fd)
        st = os.fstat(event.fd)
        self.assertEqual((st.st_dev, st.st_ino), self.inode_of[self.FILES[row][0]])
        return event

    def test_revoking_one_of_three_grants_leaves_the_other_two_in_force(self):
        core = self.real_core()
        injector = core.injector
        injector.await_banner()
        self._await(
            lambda: shims_of(core.pid),
            lambda shims: len(shims) == 2,
            "this run needs two realms, each under its own real shim",
            timeout=15.0,
        )

        conn = core.connect()
        grants = [
            self._petition(conn, injector, realm) for realm in ("realm-0", "realm-0", SECOND)
        ]
        given = [
            self._designate(conn, grants[0], injector, 0),
            self._designate(conn, grants[1], injector, 1),
            self._designate(conn, grants[2], injector, 2, while_up=core.physical.grants),
        ]
        handed = [("handed", event.designation_id) for event in given]

        # == enumeration ======================================================
        panel = self._await(
            injector.grants_panel,
            # The agent has its descriptor a turn before the realm does, and the
            # file is listed once both halves have settled.
            lambda snap: snap["state"] == "shown" and handed[2] in snap["rows"],
            "the chord did not raise the grants panel with the third file on it",
        )
        self.assertEqual(
            injector.describe()[0]["state"],
            "shown",
            "the panel's state says it is up and no card is on the human's screen",
        )
        self.assertIsNone(panel["selected"], "nothing may be selected before the human moves")
        rows = panel["rows"]
        self.assertEqual(
            [kind for kind, _ in rows],
            ["grant", "handed"] * 3,
            f"three live grants, each with what it handed over: {rows}",
        )
        self.assertEqual(rows[1::2], handed, "each file is listed under the grant it came from")
        listed = rows[0::2]
        self.assertEqual(len(set(listed)), 3)

        # == revoke the middle one ============================================
        # Confirming with nothing selected takes nothing back.
        self.assertEqual(injector.confirm(), "queued")
        self.assertEqual(injector.navigate("first"), "queued")
        self.assertEqual(injector.navigate("down"), "queued")
        self.assertEqual(injector.navigate("down"), "queued")
        panel = self._await(
            injector.grants_panel,
            lambda snap: snap["selected"] == listed[1],
            "the selection never reached the second grant",
        )
        self.assertEqual(panel["rows"], rows, "moving the selection revoked something")
        self.assertEqual(injector.confirm(), "queued")
        panel = self._await(
            injector.grants_panel,
            lambda snap: listed[1] not in snap["rows"],
            "the revoked grant is still listed as live",
        )
        self.assertEqual(
            panel["rows"],
            [listed[0], handed[0], listed[2], handed[2], handed[1]],
            "one grant left the list; the file it handed over is still held and still listed",
        )
        self.assertIsNone(panel["selected"], "a second Enter must not revoke a second grant")
        self.assertEqual(injector.cancel(), "queued")
        self._await(
            injector.grants_panel,
            lambda snap: snap["state"] == "none",
            "Close did not take the panel down",
        )

        # == the other two are in force, and the revoked one is not ===========
        with self.assertRaises(errors.Revoked):
            _Ask(conn, grants[1]).result(self)
        self.assertEqual(injector.picker()["state"], "none", "a refused ask raised a picker")
        for row in (0, 2):
            self._designate(conn, grants[row], injector, row)

        # The residue: the revoked grant's descriptor still reads its file.
        body = self.FILES[1][1]
        self.assertEqual(os.pread(given[1].fd, len(body) + 1, 0), body)

        conn.close()
        core.terminate()
        entries = core.entries()

        # == the journal ======================================================
        revoked = [e for e in entries if e["kind"] == "grant_revoked"]
        self.assertEqual(
            [(e["grant_id"], e["scope"], e["cause"]) for e in revoked],
            [(f"grant-{listed[1][1]}", "grant", "operator")],
        )
        refused = [
            e
            for e in entries
            if e["kind"] == "use_decision" and e.get("verb") == "designate_file"
            and e.get("decision") == "refused"
        ]
        self.assertEqual(
            [(e["grant_wire_id"], e["refusal"]) for e in refused], [(grants[1].id, "revoked")]
        )
        settled = {
            e["designation"]: e for e in entries if e["kind"] == "designation_settled"
        }
        self.assertEqual(len(settled), 5, "three before the revoke and two after")
        for at, (event, realm) in enumerate(zip(given, ("realm-0", "realm-0", SECOND))):
            entry = settled[f"designation-{event.designation_id}"]
            self.assertEqual(entry["principal"], DEMO_IDENTITY)
            self.assertEqual(entry["realm"], realm)
            self.assertEqual(entry["grant_id"], f"grant-{listed[at][1]}")
            self.assertEqual(
                (entry["st_dev"], entry["st_ino"]), self.inode_of[self.FILES[at][0]]
            )
