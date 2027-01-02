# Headless integration suite — CI entry-point contract

Phase-1 integration tests: spawn `vitrind --headless`, drive it with the
Python SDK, assert on the wire and on the flight recorder (plan
`docs/plan/01-phase-1-mvp.md` §2).

**Status: active.** The CI `integration` job (`.github/workflows/ci.yml`)
runs this suite on every PR.

## Why this exists next to `cargo test --workspace`

It is not redundant with the unit tests, and the distinction is the point.
The in-process tests in `crates/vitrin-core/src/session.rs` build a runtime
by calling `start_realm_in` directly — so they never execute `run_session`,
the function that orders startup in the shipped binary.

That leaves one class of regression invisible to them: **startup ordering**.
Issue #77's trap T1 is the example. If a change ever registers the shim
socketpair's event source *after* the fork, the shim blocks on `configure`
forever, every real session wedges permanently and silently, and
`cargo test --workspace` stays entirely green. Only a test that runs
`target/debug/vitrind` catches it.

Everything here therefore drives the **shipped binary** over a real Unix
socket with a real forked realm. Nothing constructs a runtime in-process.

## Layout

**Definition-of-done note (issue #111, plan §5 D12):** only the rows marked
**mock-free milestone gate** below may be cited as evidence that M1.2–M1.5 is
done. Every other test here is a **component test**: it drives the shipped
`vitrind` binary (so it still catches the startup-ordering and wiring bugs
`cargo test --workspace` structurally cannot — see above), but it does so
against `vitrin-mock-shim` on the far seam, which the mock-free gates must
never use as their evidence source. Component tests stay green and keep
their value; they are just never a substitute for the named gate.

| File | Role | Mock-free milestone gate? |
|---|---|---|
| `run.sh` | CI entry point. Bash, exit 0 = pass. | — (harness) |
| `harness.py` | `Core` — boots the binary in a throwaway `XDG_RUNTIME_DIR` (defaults its shim to `vitrin-mock-shim`, `MOCK_SHIM`, unless a real shim path is passed); `IntegrationTest` — per-test deadline and core reaping. Since P2.6.2 (#186) it also owns everything confinement changed for a test that wants to observe a realm: `shims_of`/`await_shims` (the shim is a *grandchild* now), `exe_identity`/`file_identity` (the shim's `comm` no longer identifies it), `realm_dir`/`storage_dir`/`app_output`/`all_app_output` (an app's diagnostics and artefacts are no longer on the core's stdout, and one of those two directories is deleted at shutdown). See "What confinement changed for every gate here" below. | — (harness) |
| `test_runtime_wiring.py` | **Component test.** Issue #77's acceptance criteria (startup-ordering trap T1) against the real core + `vitrin-mock-shim`, issue #284's: a confined realm killed in bring-up has its last words repeated in the core's own output; and issue #350's: a petition naming `designate_file` is granted at the shipped default and refused `unsupported`, whole, at `--isolation=off` and `--landlock=off`. Also the refusals that come first at startup, read off the process: a core below the isolation floor exits 1 and names the failing probe (#185, #310), with the kernel made to refuse `unshare` by a seccomp filter. Never a milestone gate — it predates and is orthogonal to M1.2–M1.5. | No |
| `test_hostile_client.py` | **Component test.** P1.9.3 (#46)'s *policy* half, which `fuzz/` structurally cannot make: given a real Unix socket and a real forked realm, a peer sending bytes no conformant SDK would construct is killed while the core and every other connection keep serving. Two disjoint outcomes are asserted, matching where each violation is caught — **protocol-level** ones (`pre_handshake`, `auth_failed`, `version_unsupported`, a second `hello`, a truncated `hello` payload) get a best-effort `vitrin_handshake.error` before the close, while **transport-level** ones (a header lying about its own minimum size, an fd count the protocol cannot express, an fd flood) are caught in `vitrin-ipc` below the layer that could attach an error to anything, so the peer gets a bare close and that absence is itself the thing under test. Also the peer that never stops *writing* (GHSA-m327-vrg8-qjjc): while a confined realm floods the core, newcomers are answered and the dead-man switch (SIGUSR1, as in `test_real_deadman.py`) fires; a shim that commits without waiting for `frame_done` is closed `resource_exhausted`; a connection the core closed is not read further. And the descriptor that is slow to *close* (GHSA-324v-j43p-g446): one refused, one past what a message may carry and one legally committed as `kind=dmabuf` by a confined realm each take 30 s to close, and the core goes on answering, fires the dead-man switch and exits on SIGTERM at once. And the semantic tree that is cheap to send and dear to read (GHSA-xw4h-mw8h-qx9r): with 60 trees at the format's bounds pushed and none committed, one on each of 16 surfaces, or one with every commit, newcomers are answered within 2 s, the core's CPU time and peak memory stay bounded, and the dead-man switch fires. Plan §5's P1.9.3 row asks for "hostile-client tests in CI" and this is them, but it is **not** one of D12's named mock-free gates: the far seam here is `vitrin-mock-shim`, and the memory-safety half of #46 is `fuzz/`'s. | No |
| `test_journal_reader.py` | **Harness test.** `Core.entries` on a flight recorder that is still being written, with nothing booted: a last line without its newline is left for the next read while the core runs, and is an error once it has ended; a broken line anywhere else is always an error. | No |
| `test_recorder_bounds.py` | **Component test.** GHSA-3fgp-rjxf-j6v6: what a hostile agent or a full disk can cost the flight recorder of the shipped `vitrind`, over a real socket and with `vitrin-mock-shim` as the realm. Refusals alternating between two verbs, repeated stale answers, and stale answers that never repeat each leave a bounded number of journal lines with every use still counted; and a log whose writes fail for longer than the recovery burst lasts resumes, in the same run, once they can succeed. The failing disk is an `RLIMIT_FSIZE` on the running core, because filling a real filesystem on a shared runner is not something a test should do. | No |
| `test_tree_walking_skeleton.py` | **Component test.** M2.1's walking skeleton (P2.1.7, #329): the shipped `vitrind` serves the tree `vitrin-mock-shim --tree` pushes with every frame, and the Python SDK's own deserializer and `find(role, name)` return the pushed button over a real socket and a real sealed memfd; a later observe is a later commit (the version moves and the name with it, so a stale tree would fail), and a realm whose shim pushes nothing serves the empty tree at version 0. **Not asserted:** anything about a real app's tree, or that a found node is the element named — the tree is the mock's, which is the seam M2.1 names and the reason the plan gives M2.1 no gate; ★P2.1.9 proves both against real Firefox. | No |
| `test_semantic_coverage.py` | **Generator and lint.** P2.1.8 (#330): boots Firefox ESR, Chromium, a GTK 4 app, a Qt 6 app and a GPUI (AccessKit) app, each in a realm under the shipped `vitrind` and the real C shim, reads each tree through the SDK's `observe_tree`, and renders `docs/book/src/semantic-coverage.md` from what it measured (node count, roles mapped, names present, actionable nodes, live-update latency). Since P2.3.10 (#411) a second boot of each app, with a long text and two lists of 500 rows, measures three more: how much of the text an agent reads, how many far rows it can bring into view and how many of those took the wheel, and how much of a virtualized list it can read. The measuring half runs only with `VITRIN_SEMANTIC_COVERAGE` set, in CI's `semantic-coverage` job, which has the pinned fixtures and diffs the result against the published page; here it skips with that reason. The lint half always runs: every published cell is a measured number or a footnoted `not tested`, never prose. **Not asserted:** that a found node is the element named — that is ★P2.1.9's. | No (M2.2's coverage half, not a gate) |
| `test_real_long_text.py` | P2.2.9 (#408): the matrix's GTK 4 and GPUI (AccessKit) apps, in realms under the shipped `vitrind` and the real C shim, hold a 438,000-byte text in their "Notes" field. An agent reads all of it from the field's `text_run` children, and again in the SDK's outline and text pages, each under 16 KB (P2.2.10, #410); a changed line reaches it as deltas under 16 KB with at most two runs changed; a `type_into` at the epoch before that edit is `stale`, for the text; a text past the shim's 1 MiB says that it is cut. Runs in CI's `semantic-coverage` job, which has the pinned fixtures, and skips elsewhere. | no |
| `test_actuation.py` | **Component test.** P1.8.3 (#42): the SDK's actuation API and typed grant-error exceptions against the real core + `vitrin-mock-shim`. Superseded, for milestone purposes, by `test_real_actuation.py` below. | No |
| `test_multi_realm.py` | **Component test.** WS-E.1.2 (#208): the shipped `vitrind` boots three configured realms and gives each its own shim process, `$XDG_RUNTIME_DIR/vitrin-0/<id>/` tree and realm lock; killing one leaves the other two `Running` with exactly one `realm_died`, and the killed shim is reaped rather than left a zombie (a `SIGCHLD` reaper that stopped at the first realm would leave one); **a grant over the killed realm then refuses `NoSurface` while a survivor's grant still captures** — liveness is judged against the realm a grant names, and judging it against *any* live realm is fail-open across realms; **and the write-side twin: each grant's actuation is delivered into the realm that grant names, hidden or not** (WS-E.1.6/#212 — until it landed the session had one delivery target and every other grant was refused `OperationFailed`; `seat_delivered` names the realm that received each event, so the journal can say *which app* got the keystroke, and here it must name two different ones); a `realm.toml` over the 16-realm cap, without `realm-0`, or with two ids that would fight over one entry in the flat runtime tree (`foo` vs `foo.lock`) is refused at startup naming the numbers, the client-visible consequence, or both colliding ids. Lives here rather than only in `cargo test` for the same reason `test_runtime_wiring.py` does: the multi-realm change put a **loop** inside `run_session`'s startup ordering, and a regression that hoisted it above `install()` would wedge every shim after the first while leaving the in-process tests green. Never a milestone gate — the realms run `vitrin-mock-shim`, and it asserts nothing about which realm the output shows or whose pixels a capture carries; that is `test_two_realms.py`'s (WS-E.1.3, #209). | No |
| `test_demo.py` | The **M1.5 named acceptance gate** (P1.8.7, #110): `examples/agent-demo/run_demo.py`'s headless venue, imported and run against the real chain — `vitrind` → real `vitrin-shim` → real `form-target`, never `vitrin-mock-shim` — with the process spine asserted by ancestry and the clicks/types recorded verbatim at the chokepoint. **The demo is goal-directed and the criterion is a positive content check, not a diff.** The agent is handed a task record it did not author, locates each field by its marker colour in its own capture, clicks, types, confirms ink landed *inside* that field, clicks the located submit button, and then the gate demands that the confirmation frame carry three full-width bands whose colours are exactly what **this task's** 36-bit checksum produces, in order (`examples/agent-demo/README.md` is the normative encoding) — plus the complement, that a *wrong* task's bands do **not** match that same frame — plus the app's own byte-exact `SUBMIT … canon=<hex>` line, the out-of-band ground truth beside the pixels. Every earlier headless threshold ("≥ 400 changed px and a ≥ 64 px dense run", and the 24 px before it) was **deleted, not reworded**: those numbers were derived against `weston-terminal` glyph cells and swapping the app invalidates the derivation. **Two disclosures.** (1) `form-target` is **repo-authored** (`shim/tests/form_target.c`) where `weston-terminal` was third-party; it is a real Wayland client and is neither `vitrin-mock-shim` nor `mock_core.c`, so D12 holds literally, but "the app is written by the same repo that asserts on it" is fair criticism — mitigated by the `click-target` precedent in the M1.4 gate and by the third-party rungs below staying green. (2) The receipt is a **checksum, not glyph recognition**: the agent reads back a function of the record, never the characters. Binary-free classes ride along: `DemoUsesNoMockShim` (grep-proof), `ReceiptEncodingIsPinned` (the Python reference vs. the C and JS restatements), `ReceiptDecodingIsDiscriminating` (wrong/reordered/thin bands rejected), `TaskInputIsValidated`, `DefaultTaskAgreesAcrossLaunchers`, and `ChangeProfileShapeMetrics` — which now pins the **focus-ring trap**: a ring drawn *inside* the field is rejected by the inset rectangle, and the same ring measured *without* the inset is accepted, proving which mitigation does the work. Same C-shim env contract; the nested venue (real Firefox) is workstation-only (`shim/docs/firefox.md`). | **Yes — M1.5** |
| `test_real_ransomware.py` | The **M2.5 ransomware gate** (P2.6.9 ★, #193; M2.5 closes with ★P2.7.6 #200): the repo-authored `ransom-payload` runs in a real realm and its **measured write set equals exactly {designated fds} ∪ {realm private storage}** — a set equality, not an "implemented confinement" claim. Real `vitrind` → real `vitrin-realm-init` → real `vitrin-shim` → real `ransom-payload` → real SDK, no mock on any seam; the payload holds the per-realm `designation.sock`, so this is the **app-side mock-free receipt P2.6.6/P2.6.7 left owed** (the shim's disposition is `relayed`, not `no app is connected`). **The write set outside the grant is empty, confined:** the payload attempts a self-cleaning `O_EXCL` canary create into the host home, `/`, `/etc`, `/run` and the core.sock's directory (all refused `ENOENT`/`EACCES`) and into its own private storage `{/run/vitrin,/vitrin/home,/tmp,/dev/shm}` (all succeed, being the realm's own) — the equality's two halves. **The positive control is in the same run:** at `--isolation=off` (no mount namespace) the host home the confined run could not reach IS reachable, so the negative is not satisfied by a home that was never reachable (the #138 lesson); the payload only ever creates and unlinks one `O_EXCL` canary, never a real file. **The designated fds are the only writable authority, and the journal is a second witness:** the agent designates a read and a read-write fixture, the payload writes through each (read-write succeeds, read-only is the kernel's `EBADF`), and the core's `designation_settled` journal — its `(st_dev, st_ino)` set and its delivered count — equals what the payload reported receiving, so a payload that lied would contradict the journal. **A symlink row is refused, not followed** (`RESOLVE_NO_SYMLINKS` → `unresolvable`), and the "racer wins without it" control is authored in-process here (the guarded half is `picker/resolve.rs`'s in-crate racer, the confirm→open window being unsynchronisable from a test process). **A designated directory is not a way out of the realm** (GHSA-v3r7-86c8-7868): the agent receives a directory, and the next designation, a file, is the *first* thing the app receives; the payload `fchdir`s to whatever it is handed and would climb `..` to a host file and a host listener, which the same run's probe reaches by name at `--isolation=off` and not at the default. **A listed row replaced by a FIFO, a socket or a directory before the confirm is refused and the core keeps serving** (GHSA-grfj-f3c7-9mwr). **The kernel and measured tier are printed** (`vitrind --print-isolation`), and the write-set claim is qualified where the P2.6.3 ladder reports a missing right (below Landlock ABI 3 a read-granted *path* is still truncatable — Correction 2). **Two disclosures.** (1) `ransom-payload` is **repo-authored** (`shim/tests/ransom_payload.c`, R2.7): no third party enumerates its own write attempts; mitigated by the third-party rungs (`test_real_app.py`, `test_real_gtk.py`, `test_real_firefox.py`) staying green in the same run, by the journal as an independent witness of the designated writes, and by a receipt-frozen breakage in the watched-failing list — and it does **not** rule out a payload bug under-reporting its own attempts against *undesignated* paths (the journal never sees those), which is why each such target is shown reachable at `--isolation=off`. (2) The **picker-spoofing rung** has two halves. **Headless, in CI:** the payload's `--replica-picker` paints a counterfeit picker and keeps repainting it while the genuine one is up; the trusted band does not move, and none of the counterfeit's colours is in the genuine card's pixels although the realm's own view has them under it. **On DRM only** (`VITRIN_RANSOM_DRM=1`, a VT of its own, a person at the keyboard; [`docs/drm-bringup.md`](../../docs/drm-bringup.md) step 18): the keys that choose a file in the genuine picker never reach the counterfeit, which hears `Up` before and after. Headless does not stack the consent grab, so this half **SKIPS** in the `integration` job; the `drm-vm` job runs it in a QEMU guest ([`tests/drm-vm/run.py`](../drm-vm/run.py)), a virtual machine and not hardware. It passed on hardware on 2026-12-28; the record is in step 18. `DemoUsesNoMockShim`-style ancestry (`vitrin-mock-shim`/`mock_core.c` appear nowhere in the process tree, asserted by inode) rides along. Same C-shim env contract as the rest of the real-app ladder. | **Yes — M2.5 (ransomware half)** |
| `test_real_ssh_localhost.py` | The **M2.5 network gate** (P2.7.6 ★, #200; M2.5 closes with ★P2.6.9 #193): five measured claims about a confined realm, each with its control in the same run. Real `vitrind` → real `vitrin-shim` (matched by inode) → a Python app in a confined realm (`egress_probe.py`), no mock on any seam. **(1)** Real `ssh localhost` in the realm ends in `Connection refused`; the same command line outside exchanges banners with the gate's own `sshd`, before and after, and `sshd` logs those two connections and no third. **(2)** An abstract socket bound under a nonce of the run's is `ECONNREFUSED` in the realm; the same probe outside gets a byte back. **(3)** `find / -type s` in the realm yields **exactly** `wayland-0`, `designation.sock` and `a11y-bus`, a set equality; the same `find` outside sees the core's `core.sock` and a session bus. At the shipped default Landlock will not list `/`, so there `find` is started at every mount point as well, and a second realm at `--landlock=off` runs the bare command. That realm has no directory that can be entered and not listed, outside the host's `/etc` and `/usr`, and the host's two sockets are not there by name either. The egress proxy's socket is a TCP listener on the realm's own loopback, so `ss` is what lists it: that one listener with a proxy, none without. **(4)** `tcpdump` in the realm's own network namespace counts what leaves the realm while the app tries the ways out it knows (HTTP `CONNECT`, SOCKS5, and past the proxy over IPv4 and IPv6): 0 without a grant, more than 0 from the same capture once there is one. A second `tcpdump`, in the network the proxy is in, counts everything there. All four numbers are printed, and apart from them the packets of the lookup a petition causes before the human answers. Neither capture may have dropped a frame, and the filter is shown to count a frame that leaves. **(5)** `curl` fetches known bytes from the gate's own TLS origin at `NAME:443` under a grant; the name is moved to another address and is refused, and works again once it is back; then the grant is revoked on the core-drawn grants panel (three times) and expires (three), while the realm asks for one connection after another and holds one open. Every time is printed. How long after the end the first refused `CONNECT` was asked is held against the slowest refused `CONNECT` of the run, by the median. The open connection's EOF comes after the core has drawn its turn, so it is held against the answer to that first refusal, and every one of them against twenty times what the core takes to draw a selection on the panel. `ssh`, `sshd`, `curl`, `find`, `openssl`, `tcpdump`, `dbus-daemon`, `ss` and `ip` are third-party on purpose (R2.7); where one is missing the gate skips and names it, and under `VITRIN_REQUIRE_REAL_APPS=1` it fails. What it does **not** show: that the system has no ambient reachability. `vitrin-egress-proxy` is a host process outside every realm, with all of the host's network (Q11). | **Yes — M2.5 (network half)** |
| `test_real_a11y_isolation.py` | The **M2.2 isolation gate** (★P2.1.10, #332; M2.2 closes with ★P2.1.9 #331): **no route from inside a realm reaches the host session's accessibility bus**, attempted rather than inferred. A hostile Python probe (`a11y_isolation_probe.py`, copied into a scratch directory the realm's `binds` names, the `p311_realm_probe.py` arrangement) runs **as the realm's app** under the shipped `vitrind`, the real `vitrin-shim` and the real `dbus-daemon` the shim starts in the realm, and tries **six pinned routes**: the composed environment, every readable `/proc/<pid>/environ`, the well-known runtime-directory bus paths plus a walk of the runtime-shaped trees, every abstract socket `/proc/net/unix` lists, `org.a11y.Bus` activation (`GetAddress` with auto-start, `StartServiceByName`) on every bus reached, and the owner of `org.a11y.atspi.Registry` on every bus reached. **The host it attacks is built by the harness for the run** out of real `dbus-daemon`s — a session bus at the core's `$XDG_RUNTIME_DIR/bus` with `org.a11y.Bus` activatable (the probe file's `--stand-in` mode plays `at-spi-bus-launcher` and the registry), an accessibility bus on an abstract name and at `at-spi/bus` — so the gate means the same on a runner with no desktop; both host addresses are in the core's environment **and** allow-listed in `realm.toml`, the operator's worst case short of `binds`. Buses are told apart by `GetId`, asked of each host daemon by the harness: the probe only reports. **Three arms, one argv, one runtime tree** (the three `realm.toml`s compared byte for byte): the shipped default and `--landlock=off` must reach **no bus but the realm's own** on any route, with no unanswered connect and no walk truncated, the private bus listing nothing activatable and its registry owned by the shim; `--isolation=off` is the **positive control in the same run** — every structural route must reach the host there. **Two host-side witnesses** besides the probe: an activation counter the stand-in writes (zero after each confined arm, at least one after `off`), and the **shim's own `/proc/<pid>/environ`**, read from the host, which must carry both host addresses — the control for the hygiene route, since an app that never saw an address offered to nobody proves nothing about the shim dropping it. The route list is pinned in the gate (count 6) and checked against the probe's `ROUTES`, its `A11Y-BEGIN` and every arm's `A11Y-ROUTE` records, so deleting a route turns it red. **Published as two tiers (R2.6)** on `docs/book/src/limits.md` (`no-accessibility`): five routes closed **structurally** by the realm's namespaces, and the composed environment closed by **hygiene** — which the `off` arm shows does not hold alone, since the core's own environ still carries what the shim dropped. **Watched failing before it was cited** (P1.9.8), six constructed breakages, each red on the assertion meant for it: the operator binds the host's `at-spi/` directory (runtime-dir route reaches the host a11y bus); the confined arm run at `--isolation=off` (the host-side activation counter); a route deleted from the probe (the pin); the host's `org.a11y.Bus` service removed (the positive control); the host addresses not allow-listed (the hygiene control); and the shim's `names_a_bus` made to keep `DBUS_*` (the app's environment names the host session bus). **Not claimed:** the reverse direction (a host process joining a realm's bus), other protocols (X11 root-window properties; the core socket is `p311_principal_socket_reach.py`'s), and human accessibility. Same C-shim env contract as the rest of the real-app ladder; no new CI wiring. | **Yes — M2.2 (isolation half)** |
| `test_real_app.py` | The **M1.2 exit gate** (P1.9.6, #105): the whole real chain — real `vitrind` → real C shim → real `weston-terminal` — with no mock on any seam. Skips without a built C shim; see the env contract below. | **Yes — M1.2** |
| `test_real_gtk.py` | The GTK rung of the real bring-up ladder (P1.6.6, #106): real `vitrind` → real C shim → real `gtk-entry-probe`, reusing `test_real_app.py`'s real-app mode. Supporting evidence for M1.2's render half, alongside `test_real_firefox.py`. **Was RED at the shipped default on a host whose image decoding runs in a nested sandbox** (P2.6.3, #187) — GTK 3.24 hands an SVG icon to `glycin`, `glycin` spawns `bwrap`, a Landlock domain denies its first `mount(2)` unconditionally, and `gtkiconhelper.c` aborted the app. **Green at the shipped default since 2026-08-15**, when `vitrin-realm-init`'s K9b made a realm refuse nested user namespaces, so `bwrap` fails at `unshare(CLONE_NEWUSER)` with a message `glycin` recognises and `glycin` takes its own no-sandbox fallback. Nothing was skipped, exempted or widened; the decode now runs **unsandboxed**, which is what `landlock-breaks-nested-image-sandboxes` on `docs/book/src/limits.md` publishes. | Supporting — M1.2 |
| `test_real_firefox.py` | The Firefox rung of the real bring-up ladder (P1.6.6, #106): real `vitrind` → real C shim → real pinned Firefox ESR, asserting a real rendered colour and the globals contract, with no mock on any seam. Supporting evidence for M1.2's render half. **Was RED at the shipped default on a host whose image decoding runs in a nested sandbox**, for the identical reason and at the identical GTK assertion as the `test_real_gtk.py` row above — the pinned `firefox-140.12.0esr` draws GTK 3.24 chrome, so it died the same way. **Green at the shipped default since 2026-08-15** for the same reason that row gives. See `landlock-breaks-nested-image-sandboxes` on `docs/book/src/limits.md`. | Supporting — M1.2 |
| `test_real_capture_fidelity.py` | The **M1.3 exit gate** (P1.8.5, #107): an agent captures a real `solid-client` frame through the real chokepoint; its dominant colour is the served colour, it agrees with the core-internal capture (`vitrind --capture-dump`) by SSIM + per-pixel tolerance via `vitrin-golden-cmp`, and capture-path rate-limit + expiry refuse as `rate_limited`/`expired`. Same C-shim env contract. | **Yes — M1.3** |
| `test_real_actuation.py` | The **M1.4 actuation gate** (P1.8.6, #108): an agent's `grant.pointer` click lands on a real `click-target`'s observed feature (dominant colour flips, D10) and `grant.text` types `héllo→世界` intact into a real `gtk-entry-probe` (D7), each confirmed by the agent's own `observe()` and recorded at the chokepoint. Also carries the **cross-realm actuation guard** (WS-E.1.2 review): two realms, two real `click-target`s, and a grant naming the realm the seat does *not* serve is refused with **no app reporting the click** — proved by `click-target`'s own `HIT` line rather than by the core's account of itself, and bounded by a delivery latency the same run measures. Same C-shim env contract; the GTK rung skips without GTK. M1.4 additionally needs #109, whose **hold-Esc half** is the `test_real_deadman.py` row below and whose **consent half** is the `test_real_consent.py` row below it (#138) — with the scope that gate deliberately does *not* cover recorded under "What the consent gate still does not prove". **Its D7 typing rung was RED at the shipped default on a host whose image decoding runs in a nested sandbox** (P2.6.3, #187), which made this — a **named milestone gate** — the most expensive casualty of the Landlock mount denial. Same cause as the two rows above: `gtk-entry-probe` → `glycin` → `bwrap` → `mount(2)` `EPERM` → `gtkiconhelper.c` abort. **Green at the shipped default since 2026-08-15** (K9b: the realm refuses nested user namespaces, so `bwrap` fails at the namespace with a string `glycin` recognises); re-measured on this repo's box that day, `héllo→世界` intact with 4324 pixels changed. The pointer and cross-realm rungs always passed. Not skipped, not exempted, and widening the ruleset was measured not to repair it — `landlock-breaks-nested-image-sandboxes` on `docs/book/src/limits.md` carries the measurement in full. | **Yes — M1.4 (actuation half)** |
| `test_real_deadman.py` | The **M1.4 dead-man gate** (P1.7.4, #109): a completed hold-Esc chord, applied over a real `click-target` through the real core, revokes a live grant — `observe()` and `grant.pointer.click()` both refuse `Revoked` on the very next check, the real app's target stays unflipped (read from `--capture-dump`, bypassing the now-revoked grant entirely), and the flight recorder journals `dead_man_triggered` then `grant_revoked`. Headless has no physical key to hold, so a `SIGUSR1` to the core (only meaningful on a `dead-man-injector`-feature `vitrind` — see `run.sh`) stands in for the hold; the nested recipe for a *real* held Escape is `shim/docs/firefox.md` §9. Same C-shim env contract as the rest of the real-app ladder. | **Yes — M1.4 (dead-man half)** |
| `test_real_semantic_firefox.py` | The **M2.2 semantic gate** (★P2.1.9, #331; M2.2 closes with ★P2.1.10 #332): real `vitrind` → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR on `shim/tests/firefox/pages/semantic-gate.html`, with the shim's private accessibility bus (a real `dbus-daemon`) and the real SDK over a real socket. The agent reads the tree with `observe_tree` and calls `find("button", "Charlie")`; the page also has a link named "Charlie", so only the role tells them apart. **`find` returning a node is not evidence that it is the right one**, so the gate closes the loop through pixels in three steps: (1) every page element is painted where its bounds say, translated to the view, checked inside each rectangle and in a ring outside it; (2) a click at the centre of Charlie's rectangle; (3) Charlie turns `#ff00ff` and every other pixel of the document is unchanged. Bounds are in buffer coordinates and E2.1's core serves them untranslated (`docs/protocol/12-semantic-nodes.md`), so the gate translates them itself with the core's placement rule (`ViewGeometry::place`: centred below the trusted band, 1:1); step 1 is what checks that translation, and the core-side translation is E2.2's. **R2.7 is in its docstring:** the assertion rests on repo-authored page content inside third-party Firefox, and a frozen receipt (`?frozen`) is item 1 of its watched-failing list, which records six breakages watched red and one tried and found not discriminating (GetExtents in parent coordinates, which Firefox answers like window coordinates here). Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | **Yes — M2.2 (semantic half)** |
| `test_real_semantic_delta_size.py` | The **M2.3 measurement gate** (★P2.2.7; M2.3 closes with ★P2.2.8): real `vitrind` → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR, driven by the real SDK through a scripted session over two checked-in pages: P2.2.1's identity corpus (`identity-corpus.html?driven#all`, its 24 traces of the three mutation classes played one step per press on the page's "Next step" button, 128 steps) and an article-sized page (`browse-article.html`: loading comments, filtering by typing, sorting a table, a disclosure, paging, scrolling). A driver grant acts and observes until the page's marker names the step and the tree has stopped changing; only then does a second, **measured** grant observe, so each delta covers one whole step as an observe-act-observe agent receives it. The number is `tree_ready`'s `size` as the core served it (`TreeObservation.size`), beside the full-tree baseline (the canonical encoding of the same tree, checked equal to the wire size on each grant's first, full reply). **Fails when the median delta is over 8 KB** for the session, for the corpus or for the article page alone: the corpus's whole tree is about 7.5 KB, so the corpus alone could not fail it. Prints the table `docs/benchmarks/semantic-deltas.md` publishes and, with `VITRIN_DELTA_SIZE_OUT`, writes every step as JSON. The `file://` corpus stands in for the plan's "local static server": a server on the host is unreachable from a realm (`RealConfinementNetns`), and a read-only bind is as pinned. Boot and spine in `firefox_realm.py`, shared with ★P2.2.8. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | **Yes — M2.3 (measurement half)** |
| `test_real_node_stability.py` | The **M2.3 correctness gate** (★P2.2.8; M2.3 closes with ★P2.2.7): real `vitrind` → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR on P2.2.1's identity corpus (`identity-corpus.html?driven#all`), driven step by step by the real SDK. Before each step the agent holds a `NodeRef` to every element the page labels (`aria-description="t:LABEL"`, which names the logical element and which identity never reads); after it, each reference must resolve to the node with the same label or raise `NodeInvalidated`. **Ground truth is the app's, twice:** the label on every resolved node, and, for one element a step in rotation, a press at the node's bounds translated to the view, answered by the page's receipt band (`receipt:N:LABEL`, written on `pointerdown`), so the core cannot agree with itself. **Zero silent mis-bindings** over the corpus, judged within traces as P2.2.1 judges them; the per-class re-identification rates are printed beside P2.2.1's offline ones and must be within 10 percentage points. A second test takes a `node:` grant (#379) on an element of `browse-article.html` after a wheel scroll: its capture must show the element where the tree now places it, pixel for pixel the whole-realm capture's, and black where it stood before the scroll. Two more tests put another button where the held one was (`identity-traps.html`, GHSA-xrf2-jw24-f5hh): a dialog replaced by one of the same layout, and other rows drawn into the same list elements. An act at the observed epoch must be `stale` in both, a `node:` grant on the replaced button must cover nothing, and the page's receipt says nothing was pressed. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | **Yes — M2.3 (correctness half)** |
| `test_real_epoch_cas.py` | The **M2.4 epoch/CAS gate** (★P2.3.7, primary; M2.4 also needs ★P2.4.7, unwritten, ★P2.5.5 and ★P2.3.10): real `vitrind` → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR on `shim/tests/firefox/pages/epoch-cas.html`, an animation-heavy page (a button that never stops sliding, a clock and a progress bar rewritten every 50 ms, two decorations that only repaint), driven by the real SDK. ≥ 500 observe-then-act cycles: the agent observes, a driver grant presses the page's Step button, which applies the next change of a seeded schedule, the watcher waits until the core's tree shows it, and the agent acts with `click_node` at the epoch it observed. Seven classes change the target, six in PRD Doc 2 §7's invalidating ways (geometry, role, disabled, a text target's value, removal, reparenting) and one by drawing another row into its list item's elements (recycled, GHSA-xrf2-jw24-f5hh), and six leave it as it is (nothing, a colour, a sibling renamed, moved, inserted or removed, another row redrawn). **Ground truth is the page's**: it logs every press with the element and its generation. A performed act on a changed target, or one the page saw land anywhere else or not at all, is a **false accept, and one fails the gate**; a refused act on an unchanged target is a false reject, and the rate must be **at most 5%**. Every refusal is attributed to the flight recorder's `cause` for it (P2.3.1's classes, `inserted`, `layout`, `in_transition`, `gone`), with the view's invalidation counters. PRD Doc 2 §18 steps 4-5 (`examples/prd-18/steps_4_5.py`) run verbatim inside it, against the page's Search button, before the first cycle and after every 100. Prints the table `docs/benchmarks/epoch-cas.md` publishes, and with `VITRIN_EPOCH_CAS_OUT` writes every cycle as JSON. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | **Yes — M2.4 (★P2.3.7)** |
| `test_real_native_tree.py` | The **M2.4 native gate** (★P2.5.5; M2.4 closes with ★P2.3.7, ★P2.4.7 and ★P2.3.10): real `vitrind` → real `vitrin-shim` → the real `examples/native-demo` binary (egui, setting its own tree through `vitrin_semantic_surface_v1`) → the real SDK. The shim runs with its accessibility bridge switched off (`VITRIN_SHIM_A11Y=off` through `env_allow`), and its ledger must say `a11y-bridge: off`. The agent fills the form (Name, Email, City, Submit) with `find(role, name)` and node-addressed acts under `expected_epoch` only: `click` to focus a field, `type_into` to fill it, `click` on Submit, handling `stale` as PRD Doc 2 §18 does. **Ground truth is the app's:** its receipt line names exactly the text typed. **Zero bridge involvement is proved twice:** the switch, and the flight recorder's `tree_sources` entry (the core's count of latched trees and nodes by the producer the shim named with `set_tree_source`) showing `bridge_nodes=0` and native nodes above zero. A second test parses the gate's own agent functions and fails on any pointer, keyboard or text facet, bounds or frame bytes on their path. Watched failing on seven constructed breakages, each red on its own assertion (the module docstring lists them). Needs only the C shim and the demo's release build, so it runs inside `run.sh`; the `integration` job builds the demo in the step before. | **Yes — M2.4 (native half)** |
| `test_real_no_scroll.py` | The **M2.4 off-screen gate** (★P2.3.10, #411; added to M2.4 on 2026-12-28, with ★P2.3.7, ★P2.4.7 and ★P2.5.5): **an agent reads and edits a long text and acts on far rows, and never scrolls itself**. Real `vitrind` → real `vitrin-shim` → the coverage matrix's Firefox ESR, GTK 4 and GPUI (AccessKit) apps → the real SDK. Each app holds a 438,000-byte text and two lists of 500 rows: "Messages", with every row in the tree, and "Contacts", virtualized. In each run the agent reads a line near the end with `Tree.text`, types the line's number into the app's own "Go to line" and then into the text, presses a far Message with `grant.click`, and finds a far Contact with `grant.find_row` and presses it. **Ground truth is the app's:** its own labels must name the line under the caret with the text it holds now, and the row clicked; the whole text is also read back and must differ in that one line only. **The ban is checked, twice:** only the SDK's reveal and its list walk can take the pointer's `scroll`, and anywhere else that raises, also when the SDK would make the call (a test that runs everywhere watches it do so); and the flight recorder must hold exactly the scrolls the SDK sent. In Firefox the text and the full list must take none. Prints the `scroll` acts of each part per app (`[no-scroll]` lines, copied to CI's job summary). Every run is a new realm, on another line and other rows: `VITRIN_NO_SCROLL_RUNS`, 1 if unset, 3 in CI, 20 by hand for the issue's own bar. Runs in CI's `semantic-coverage` job, which has the pinned fixtures, and skips elsewhere. **Not in it:** Chromium and Qt 6, whose lists the SDK cannot work through yet; the coverage page has their numbers. | **Yes — M2.4 (off-screen half)** |
| `test_real_consent.py` | The **M1.4 consent gate** (P1.7.5, #138): a real petition raises a real core-rendered prompt over a real `click-target`; the prompt occludes the human-visible output (the exported footprint is first shown to *be* a card raster at exactly the rectangle the core named — accent ring on all four edges, exact perimeter count, opaque body, buttons, antialiased text — and then to carry zero of the app's target pixels) and never the capture path (the realm-view dump is **byte-identical** to a settled control taken while the app was watched idle, and the agent's own mid-prompt `observe()` still shows the full target and agrees with that dump through `vitrin-golden-cmp`); a mid-prompt actuation on an *already-granted* grant, on a **second connection of the same principal**, refuses `ConsentHeld` **specifically**, the app's own surface stays green in the core-internal dump, and the chokepoint's `consent_held` record falls strictly between the prompt's `shown` and its resolution in the journal; then the identical click lands after the denial (the positive control, last, because `click-target`'s flip is one-way). The decision is resolved by `PetitionRegistry::resolve_human` — asserted as `issuer: "human_consent"` — and the run brands itself `consent_policy: "interactive+consent-injector"`. Headless has no pointer for a human to click with, so an inherited socketpair named by `--consent-injector-fd N` on a `consent-injector`-feature `vitrind` stands in for the click; see "What the consent gate still does not prove" below. Same C-shim env contract as the rest of the real-app ladder. | **Yes — M1.4 (consent half)** |
| `test_real_trust_band.py` | The **trusted-band property gate** (issue #139, refs #85) — mock-free, real-app, and deliberately **not** a milestone gate: plan §5 adjudicated unspoofability out of M1.4's criteria, so this closes a tracked gap on its own terms rather than adding to a closed milestone. A real `click-target`, driven by the agent through the real chokepoint, repaints its **whole surface** from black to red, which is the strongest counterfeit available to something that cannot observe the colour it would have to match. **Since #304 inset the realm view an app that commits the size it was configured with cannot address the band's rows at all** — it is configured at `ViewGeometry::usable()` (one that ignores its `configure` and commits a much taller buffer is centre-cropped back into them and overdrawn there as before, which `band_witness.rs`'s `a_client_that_ignores_its_configure_can_still_reach_the_reserved_rows` pins; `click-target` commits what it is told) — so this gate asserts the stronger property that replaced the old one rather than the old one: the rows the core reserves are ONE colour in **both** capture artifacts (the agent's `observe()` frame and the core-internal `--capture-dump`), the same colour in both, **byte-identical before and after** a repaint that demonstrably changed everything the app owns, none of the colours the app paints, and carrying a channel below the indicator's `[64, 255]` floor so "the band is not in this capture" is proof rather than a 1-in-7-million coincidence; and the core-side witness reports `band_changes == 0` over every composite **it evaluated** (that this is every composite of the session is a fact about `BandWitness::observe` being called from `HeadlessOutput::present`, the backend's single composition path — code, not this gate). The zero is held up by counterweights in the same reply — `probe_changes` increases across the repaint, `composites` rises by **at least two** across a span containing exactly one `band` request (the bound is the point: `answer_band` recomposites before reporting, so a read pays for one composite itself and a bare "it went up" would be satisfied by a witness wired only into the reply path), `tracks_view` refuses a frozen or erased human-visible framebuffer, `band_uniform` refuses a partly-overdrawn or blended band, `refusals == 0`, and `probe_fnv` (a digest of *realm-view* rows just below the band) must equal the digest the harness computes over its own dump of the same instant. **Read `band_changes == 0` narrowly since #304**: the app cannot move those rows, so that zero is the inset's doing rather than the band's, and the same is true of `band_uniform` over an unpainted matte. The reply carries two fields for the halves that replace it and this gate asserts both — `view_reserved` (the realm view's reserved rows are the core's own matte) and `band_over_matte` (a band was drawn over it), the latter being the **only** criterion here that a build whose `composite_trust_band` is a no-op fails. Since WS-E.2.3 (#215) the reply also carries `strip_h` and `strip_changes` for the status strip, and this gate asserts **both are zero**: the strip is opt-in precisely so that a ticking clock never enters this byte-for-byte comparison, and a non-zero `strip_h` would mean `tracks_view` is about fewer rows than the gate believes. **The harness never learns the indicator colour**, and the rule the witness holds to is stricter than "export no pixels": every field must be a constant function of the run, independent of the secret's value — `band_witness.rs`'s `a_report_does_not_depend_on_the_bands_colour`, and the same check again over prompt-up composites in `…_with_a_card_up`, pin that mechanically. Same C-shim env contract as the rest of the ladder; rides #138's `consent-injector` channel and feature, so it needs no new CI wiring. **It proves a negative, not that the band is unforgeable to a human's eye** — see below. | No — property gate (#139) |
| `test_two_realms.py` | The **cross-realm capture property gate** (WS-E.1.3, issue #209) — mock-free, real-app, and deliberately **not** a milestone gate: it closes a gap this repo published (`docs/book/src/limits.md`) rather than adding to a closed milestone. Two realms, two real `vitrin-shim` processes, two real `solid-client`s painting **different** colours, and an `observe` grant on each. The claim is that a capture returns the pixels of the realm its **grant** names, never whatever is on the output: the two agents' `observe()` frames differ, each one's dominant colour is its own realm's, each agrees with **its own realm's** `--capture-dump` through the M1.3 gate's own comparator (`vitrin-golden-cmp`, `tol:1,0.001`), and — the assertion a leak actually fails — neither agrees with the *sibling's* dump. `realm-0` sorts first so it is the realm the output is bound to and `second` is hidden, which is the case the leak lived in; the gate asserts nothing about *which* realm a human sees, because that needs an eye and a display (`shim/docs/nested-multi-realm.md`). A second class asserts the hidden realm keeps painting, and its **asymmetry is the whole design**: a **static** `solid-client` in the bound realm and an **animating** `damage-client` — which repaints *only on frame callbacks*, so it is the paced case — in the hidden one. The hidden realm's capture must change across a window, because a realm that stopped receiving `frame_done` would publish one frame and freeze, and its capture would be a stale frame, which `refusal.no_surface` forbids in as many words. The bound realm's capture must **not** change, and that is what makes the first assertion discriminating: were the hidden realm's agent being served the *output's* frame, its capture would be the static one and could not have changed. **Two animating realms would have failed to tell those cases apart** — the symmetric fixture is the vacuous one, and it is rejected on purpose. Same C-shim env contract as the rest of the ladder; needs no new CI feature. | No — property gate (#209) |
| `test_layout.py` | The **layout property gate** (WS-E.1.4, issue #210) — mock-free, real-app, and deliberately **not** a milestone gate, for the same reason `test_two_realms.py` is not. A client holding every verb this core serves calls `focus()` over the wire and moves the output to the realm its grant names; the claim is that the realm which **lost** the output still captures its own pixels. That is the assertion a regression fails: with a binding nobody could move, a core serving "whatever is on the output" and a correct one agree on the bound realm forever, so `test_two_realms.py` could not have caught it. Also asserts the newly bound realm's `observe()` matches its own `--capture-dump` through the M1.3 comparator, and that the two agents are not served one shared frame. `set_fullscreen` gets the honest half CI can assert — served rather than refused, and no corruption — because the two modes are indistinguishable while the output's **usable view** and the realm are the same size, which every headless run is — *usable view*, not output, since #304 inset the realm view, so a realm spawned into an unresized output sits at `ViewGeometry::usable()` and "the output and the realm are the same size" (what this row said until then) names a condition that no longer occurs. **Not asserted:** that a human sees the focused realm change; runners have no display (D-019(4)), so that is a manual nested step. | No |
| `test_input_switch.py` | The **input-routing property gate** (WS-E.1.6, issue #212) — mock-free, real-app, and deliberately **not** a milestone gate, for the reason `test_two_realms.py` and `test_layout.py` are not. Two realms, two real `click-target`s under two real C shims, `realm-0` on screen. Two claims that could not both be stated before: an agent's `pointer.click()` under a grant over the **hidden** realm flips *that* app's surface and leaves the visible one untouched (until #212 the core refused it `OperationFailed`, so no app was reached at all), and a **physical** click at the same coordinates flips the realm the output is bound to — one round, two addressing rules, and the journal's `seat_delivered` naming two different realms with two different `origin` tags. A second class holds a physical modifier down across a real `layout.focus` and asserts the losing realm was paid its release (two `key` deliveries to `realm-0`, none to `second`), which is the drain #212's decision 3 exists for. The physical half runs through the **`physical-input-injector`** build (`--physical-input-fd N`), which feeds `input::intake_physical` — the nested backend's own entry point — and never a second, weaker path; CI has no input device and headless is the only backend it runs (D-019(4)), so without it this property has no mock-free gate. **Not asserted:** that a human at real hardware sees or feels any of it. That is `shim/docs/nested-multi-realm.md` step 9, and issue #212 says in as many words that a criterion demanding it in CI would never go green. | No — property gate (#212) |
| `test_attention.py` | The **attention-key property gate** (WS-E.1.7, issue #232) — mock-free, real-app, deliberately not a milestone gate. Two realms, two real `click-target`s under two real C shims. A physical key into the realm on screen makes a real client's `layout.focus` over the *hidden* realm refuse `Preempted` — the loop an in-realm shell is stuck in, since the Enter that sends the request is the physical input that forbids it. One `attention` line on the **`physical-input-injector`** channel then taps the run's configured chord through the same `input::physical_key`, and the identical `focus()` is admitted — **confirmed by `--capture-dump`**, not by the client's account of it: the human's next physical click flips the app in the realm the output moved *to*, read out of that realm's own core-internal dump, while the realm left behind is untouched. The same run asserts the window is single-use (a second layout use, hand still on the keyboard, refuses `Preempted` again and no second `attention_claimed` is journaled) and that a press reaching no layout holder tells nobody and journals `opened: false`. **Not asserted:** that a real Super press on real hardware produces any of it — `SeatInput::physical` is private, headless has no input device, and issue #232 says in as many words that such a criterion could never go green. That is `shim/docs/nested-multi-realm.md` step 10. | No — property gate (#232) |
| `test_real_clipboard.py` | The **cross-realm clipboard property gate** (WS-E.2.1, issue #213) — mock-free, real-app, deliberately not a milestone gate. Two realms, two real `clipboard-peer`s under two real C shims: one owns a `text/plain;charset=utf-8` selection with a known canary string, the other writes whatever selection it is offered into a file. Three `clipboard` lines on the **`physical-input-injector`** channel chord this run's configured gestures through the same `input::physical_key` the nested backend's keyboard handler calls. What is asserted is the **bound**, not "the clipboard works": the offer chord against an empty slot sends nothing and journals `clipboard_refused(offer, empty_slot)`; the promote chord fills the core's slot and **still reaches no other realm** — the sink file stays absent, which is issue #213's "a single gesture transfers nothing" checked against the receiving app rather than against the core's own account; only the second, separate chord in the realm the output moved to produces `offer_selection`, and the receiving app then has the string byte for byte through a real `wl_data_device` transfer. Exactly one `clipboard_promoted` and one `clipboard_offered`, agreeing on one BLAKE3 digest and naming source and sink realms. Finally the flight recorder **and the core's log** are grepped for the literal string and must not contain it. **Substitution stated rather than made quietly:** #213 names alacritty and Firefox, and neither can be made in CI to put a *known* string on its clipboard without a human's mouse, nor to report byte-for-byte what it received; `clipboard-peer` is a real toolkit-free Wayland client a whole Wayland connection past the seam under test, in the same role `click-target` and `solid-client` already fill. **Not asserted:** that a real Ctrl-Shift-Insert on real hardware produces any of it — `SeatInput::physical` is private, headless has no input device, and #213 says in as many words that such a criterion could never go green. That belongs in a nested manual runbook step, and **none is written**: `shim/docs/nested-multi-realm.md` carries step 9 for a held key across a switch, step 10 for the attention press and step 11 for the screenshot chord, and nothing for either clipboard chord — so the *hardware* half of this gesture, a real Ctrl-Shift-Insert on a real keyboard, has no evidence of any kind, while the chord itself is pressed here through `input::physical_key` exactly as `test_screenshot.py`'s is, and D-024's "a manual runbook step in `shim/docs/`" (`docs/plan/20-decision-log.md`) describes a step that has not been written. | No — property gate (#213) |
| `test_screenshot.py` | The **human-screenshot property gate** (WS-E.2.4, issue #216) — mock-free, real-app, deliberately not a milestone gate. One realm, one real `click-target` under one real C shim. A `screenshot` line on the **`physical-input-injector`** channel presses this run's whole configured chord (`ctrl+print` by default) through the same `input::physical_key` the nested backend's keyboard handler calls, so this gate covers **detection as well as effect** — which is why issue #216's own "CI cannot press a key" criterion is now stale, and this table says so rather than repeating it. What is asserted: one chord leaves exactly **one** file whose name the core minted (`vitrin-<epoch>-NNNN.png`, mode 600, no component a client could influence); its pixels equal the realm view **byte for byte**, decoded with stdlib `zlib` (no image codec enters this repository, in any dependency class) and compared against `--capture-dump`, the core-internal RGBA readback of the same realm — the same ground truth `test_real_capture_fidelity.py` uses, so the comparison is against a different path and not against itself; exactly one `screenshot_written` per chord, and a second chord over the same idle scene digests identically into a different file; and the whole run journals **no `use_decision` and no `grant_minted`**, which is issue #216's title checked rather than asserted. A separate class runs the shipped binary five times to prove `--screenshot-dir` refuses to start — missing path, a regular file, a symlink to a directory, a world-writable directory, a relative path — each naming its reason with a non-zero exit, **plus a control** that a clean private directory passes, without which the five would go green for a binary that refused everything. **Not asserted:** that the trusted band is absent (that is a pixel property, proved in-crate against `TrustedIndicator::for_test()`, where a positive control can locate the secret in the human-visible buffer first), or that a real Ctrl-PrintScreen on real hardware produces any of it — a nested manual runbook step, on the attention key's terms. | No — property gate (#216) |
| `test_real_gestures.py` | The **touchpad-class property gate** (WS-E.4.2, issue #222) — mock-free, real-app, deliberately not a milestone gate. Two realms, two real `gesture-probe`s under two real C shims. It closes issue #222's last open criterion: the classes `vitrin_shim_seat` grew for the touchpad — `relative_motion`, `gesture_begin`, the two updates and `gesture_end` — had no mock-free evidence at all, only in-crate component tests that end at the core's own router. What is asserted: a relative delta arrives at a real Wayland client with its **accelerated and unaccelerated halves distinct** (four different numbers go in, so a translation that copied one into the other's field fails here and nowhere else) and a pinch update arrives with `scale` — absolute since the begin, where the three beside it are deltas — carried through un-accumulated -- asserted against TWO updates inside one pinch, because with a single update a passthrough and a running product seeded at 1.0 are the same number and the claim could not fail; each begin's **finger count** arrives as sent (3 and 2, distinct, because a toolkit dispatches on it); and BOTH spellings of `gesture_state` are read at the app -- the cancelled pinch AND the completed swipe, since a polarity only ever checked in one direction is a polarity not checked; the journal names `gesture_begin`/`gesture_end` with the realm and `origin=physical`, and the C shim's own decode trace names `origin=physical` again on the FAR side of the wire -- which is the only witness there can be for that half, since the three Wayland extensions the app receives on carry no origin argument at all; the journal deliberately names **neither** `relative_motion` nor the two updates, which `record_seat_delivery` excludes for raw-rate `motion`'s own published reason; an **unpaired** end reaches nobody, in the journal and in the app's own count; and the razor — a `layout.focus` **mid-pinch** pays the losing realm's app a `gesture_end` whose state is **`cancelled`**, before the binding moves, so the app that can no longer receive the human's fingers is not left accumulating a zoom forever. Only the receiving client can settle that last one, which is why `gesture-probe` keeps a real toolkit's pairing state and reports `in_flight=none unpaired=0` at exit rather than the core reporting what it sent. Every app-side assertion is read from the probe's **own** file (`--out`), never from the core's inherited stdout: that stream is shared by the core, both shims and both apps, and wlroots' unbuffered `wlr_log` splits one log line across several `write()`s, so an app's line can arrive welded into the middle of a shim's -- a run of this gate produced exactly that, and reading app evidence out of it would make a real regression indistinguishable from the noise. A third class runs `gesture-probe` with a lock in **both** realms: a pointer constraint is **asked for by the app**, never injected, so a real client's `zwp_pointer_constraints_v1.lock_pointer` is relayed by a real shim, decided by the core and answered back as `locked` -- and the realm the output is *not* bound to makes the identical ask (with `--lock-on-map`, since an unfocused app never receives a `wl_pointer.enter` to ask on) and is answered nothing, which is what makes "a constraint is scoped to one realm" a property of the core rather than of which app was given a reason to ask. The physical half rides the **`physical-input-injector`** channel (`--physical-input-fd N`), feeding `input::intake_physical` — the nested backend's own entry point — and never a second, weaker path. **Not asserted: libinput's own gesture detection.** A real touchpad reports finger contacts and libinput is what decides those contacts are a three-finger swipe; that decision sits *upstream* of `intake_physical`, so nothing here is evidence that a human's three fingers on real hardware produce a `gesture_begin` — that is a hardware runbook step -- `docs/drm-bringup.md` step 13a, **run on the target laptop 2026-08-13**, where libinput classified ten three-finger swipes and every end came back paired, and where rung 13a-v found a defect (#275) -- on the terms issue #212 set for "a human sees it", and the DRM runbook rather than a nested one because the nested backends never see a gesture at all. Also not asserted: that a locked pointer stops moving, or that the core's cursor sprite is hidden while it is locked — the sprite exists only on bare metal (every backend CI can run passes `human_cursor: None`), so that half is unreachable here by construction (step 13a-vi). | No — property gate (#222) |
| `test_real_confinement.py` | The **realm-confinement property gate** (P2.6.2, issue #186, D-037) — mock-free, real-app, deliberately not a milestone gate: no plan document schedules a milestone here, and it closes a gap the project **publishes** (`docs/book/src/limits.md`, `README.md`, `SECURITY.md`). Real `vitrind` → real `vitrin-realm-init` → real C shim → a real `solid-client`, and the plan's criterion is discharged in **both directions in one run**, because that is what the criterion says: a canary file in the operator's real `$HOME` is `open()`ed from inside the realm and fails **ENOENT**, and the **same app with byte-identical argv** under `--isolation=off` opens it and reports the host's own `(st_dev, st_ino)`. The positive control is not a nicety — an absence over a path nothing proved reachable is satisfied by no path at all, and a gate without it prints its success line for a canary that was never created (checked: deleting the `write_bytes` turns it red on the first assertion). **Reachability is decided by inode, never by name**, and that is forced rather than fastidious: `vitrin-realm-init` binds the app's own directory at its host path, which `mkdir -p`s every ancestor onto the realm's root tmpfs, so `$HOME` *exists inside the realm* as an empty stub for any app under a development checkout — a presence test calls a correct realm a breach, which is the mistake `spawn.rs`'s parent-side canary check records having made first. `/dev/null` is probed in both runs and must open in both, so a report written by a process that could open nothing cannot satisfy the negatives. Three more classes: the flight recorder's `realm_spawned.isolation` checked field by field with **`supervisor_pid` and `shim_host_pid` matched against procfs read independently by the test** (each field there was separately made to fail from the core: the verified-namespace list, the canary count, the uid/gid map string, the two pids and the measured writable set — while `root_dev_differs` and `canaries_unreachable` are labelled in the file as **shape** assertions, since a false value refuses the spawn and the run never reaches them), and the `--isolation=off` shape asserted as explicit nulls plus a `writable_source` that says *why* it is unmeasured; the supplementary-group residual D-037(5) publishes, measured at the app — the **count** is retained while every gid renders as `overflowgid` inside a single-id map (unmapped is not dropped: the kgids are what the kernel checks against a host inode, and the parent reads their real numbers), with an `--isolation=off` control showing the same probe reporting the operator's real gids, and `/dev/input` unreachable beside it so the mount table is visibly the only barrier; and the two `crates/vitrin-realm-init-fixtures` helpers — one that unshares all six namespaces and mounts **nothing** must be **refused** at startup naming the root-**device** check — grepped for `never pivoted onto its own tree`, a needle unique to that refusal, because `verify_root_view` has two checkpoints that catch this fixture and the canary loop's message also contains the words `same device`, which is what this assertion originally grepped for and is why it went green with `verify_root_view`'s `st_dev` comparison deleted (measured 2026-08-13; `spawn.rs`'s in-crate twin had already learned the same lesson), and one that leaks an `O_DIRECTORY` handle on the **host root** must find that handle closed in the shim, compared by inode because `readlink` on it says `/` and `/` exists inside the realm too. The probe lives in `solid-client` (`--probe` / `--probe-out`, opt-in and inert without them) rather than in a fourth copy of the same wl_shm + xdg-shell boilerplate, whose three existing copies justify themselves by speaking to the shim *differently*. Since P2.6.3 (#187) it also carries a **Landlock denial, measured**: `/vitrin` is a directory the mount table has to create (it holds `/vitrin/vitrin-shim` and `/vitrin/home`, both of which *are* grants) and the ruleset does not grant, because the read set is enumerated rather than rooted — so under the shipped default the app's `open()` on it fails **EACCES**, and under `--isolation=default --landlock=off`, same core and byte-identical `realm.toml`, it succeeds. That pair is the only assertion on this page a build with Landlock deleted cannot satisfy (measured: granting every right on `/` in `landlock::grants` turns it and the `$HOME` assertion red, and nothing else on the page moves). The `$HOME` probe is exact rather than a menu of errnos for the same reason — **EACCES** when the app lives under `$HOME` (the stub exists and no rule covers it), **ENOENT** when it does not — because an `assertIn((ENOENT, EACCES))` passed identically whether or not the ruleset denied anything. Also since P2.6.3, **`RealConfinementNestedUserns`**: three runs of one app with byte-identical argv and the three `realm.toml`s compared byte for byte, so the runs differ in the flags and in nothing else. At the shipped default the app's forked `unshare(CLONE_NEWUSER)` fails **`ENOSPC`** — the errno a ucount limit produces, pinned exactly rather than as a menu, so the assertion names K9b's `max_user_namespaces = 0` as the cause instead of accepting any refusal; at `--landlock=off` it fails identically, which is what stops the gate crediting Landlock for a denial Landlock does not make (the ruleset has no hook on namespace creation); and at `--isolation=off` the same probe on the same host **succeeds**, the positive control without which both negatives would be facts about this machine's userns policy rather than about the realm. The probe forks on purpose: a successful `unshare` leaves the caller `overflowuid` and unable to write its own report, so the control run would otherwise destroy its own evidence. It asserts a change of failure **mode**, not a capability: mounting is denied to any process in a Landlock domain and always was, so a nested user namespace inside a realm was already useless. Since P2.7.1 (#195), **`RealConfinementNetns`**: the network namespace, measured from inside it, two runs with byte-identical argv and the two `realm.toml`s compared. Four claims. The realm's interface set is **exactly `{lo}`** — set equality read from `/proc/self/net/dev`, never a "does not contain `eth0`" check, which a host with an unexpected interface name walks straight through (the `--isolation=off` arm reports nine on the development box). `lo` is **UP and RUNNING and functional**, proved by a byte round-trip between two processes inside the realm, and that claim is load-bearing rather than decorative: the two refusals below are equally well explained by a realm whose networking is simply broken, and a gate without it would call that confinement — `vitrin-realm-init`'s K7 brings `lo` up on purpose, because Firefox, `dbus-daemon` and the accessibility stack all bind on `127.0.0.1` for their own plumbing. A **host loopback listener the harness itself is serving** is unreachable from inside, refused `ECONNREFUSED` or `ENETUNREACH` and not merely "not zero", because `ETIMEDOUT` would be a firewall somewhere and a much weaker fact. And a **host abstract-namespace socket** under a per-run nonce is unreachable from inside — the closure that belongs to the network namespace *specifically*, since an abstract socket has no filesystem path for a mount table to remove and would have survived P2.6.2 untouched. Three independent positive controls, because one would not do: the harness round-trips a byte to both of its own listeners *before and after* the realm runs (a listener that died mid-run leaves a refusal looking exactly like a confinement); the `--isolation=off` app reaches both from inside the app, which separates "the realm cannot" from "this binary cannot"; and the confined app's own loopback works, which separates "confined" from "no networking at all". Each of the four was measured red before being trusted, by running the confined arm at `--isolation=off` and neutralising the earlier claims in turn (2026-09-07). The probe is `solid-client`'s `PROBE-NET-*` block, report version 4 — the first three unconditional on `PROBE-USERNS`'s reasoning, `--net-connect` and `--net-abstract` taking a target because only the harness knows what it bound. Its bounded `accept` is not tidiness: an unbounded one hung the whole run the first time it met an `unshare -rn` with `lo` down, which is precisely the state being measured. **And two ways a realm's start went wrong:** `RealConfinementSymlinkedHome` refuses an app that sits in a `$HOME` spelled through a symlink, and a `binds` that names that home (GHSA-hhg4-crvh-2v5q), with a realm that starts under the same spelling as the control; `RealConfinementRestart` has the app run `chmod 000` on its `HOME`, its runtime directory or a directory inside it, and the next `vitrind` still starts (GHSA-9294-g328-r87w), with the same two sessions and no `chmod` as the control. **Not asserted:** what the seccomp filter denies (it asserts only that the journal carries a filter of non-zero size, child-asserted; `test_real_seccomp.py` is the gate that measures the denials), *which rung's* rights a real realm has — the rung number in the journal is child-asserted and the per-rung behaviour is measured in `vitrin-realm-init`'s own suite — anything at all about the read-write GPU render node, and a general escape survey. `/dev/input`'s half **skips** on a machine that has no `/dev/input` — an honest machine state, and the same absence rule applied to itself. | No — property gate (#186) |
| `test_real_seccomp.py` | The **seccomp deny-list gate** (P2.6.4, issue #188) — mock-free, real-app, deliberately not a milestone gate. It reads the shipped filter table out of `vitrind --print-seccomp` rather than transcribing it, runs the repo-authored `solid-client --syscall-probe` inside a realm and again at `--isolation=off` with **byte-identical argv** (asserted by comparing the two `realm.toml` files), and for **every row** asserts the exact errno in-realm with the outside run as that row's positive control. Three properties carry it. **Exhaustiveness is mechanical**: the row set comes from the binary, so a row added to `crates/vitrin-realm-init/src/seccomp.rs` without a probe case turns this RED, and a probe key that is neither a row nor a declared control turns it red from the other side. **The errno is exact, never `!= 0`**: three candidate syscalls already answer a non-EPERM error inside a realm before any filter exists (`request_key` → ENOKEY, `migrate_pages` → EINVAL, `uselib` → ENOSYS from the kernel itself), so a "not zero" assertion would pass on those with nothing installed — which is why two of the three are not rows. **A row that fails its positive control is reported NOT DEMONSTRATED, never counted**: `bpf` and `userfaultfd` land there on a box with `kernel.unprivileged_bpf_disabled` or `vm.unprivileged_userfaultfd` set (measured 11/13 demonstrated on Arch 7.1.8-arch1-3, 2026-08-16), and a row that fails the control while declaring no shadowing mechanism is a hard failure rather than a tolerated one. `socket(AF_PACKET)` is probed **only so the gate can say it is not a demonstration** — it needs `CAP_NET_RAW`, dropped at K10, so it fails in a realm without any filter; the socket-family row is demonstrated against `AF_VSOCK` and `AF_ALG`. The negative controls are the half that breaks an application: a filter is inherited and unremovable, so `seccomp(2)` itself (Firefox and Chromium install their own content-process filters), `get_mempolicy` (Firefox `Allow()`s it under *Required by libnuma for FFmpeg*), `fork`, `personality(0xffffffff)` and the four kept socket families must **succeed** inside the realm. **Independence is reduced and stated rather than left to be found (R2.7)**: the probe is repo-authored and its own header says so — a filter and a probe written by one repository can agree with each other and both be wrong, and the outside control run is what makes that visible. Also asserts the journal's `isolation.seccomp` object is a **size and never a policy** (rows, instructions, `evidence: child-asserted`), against an `--isolation=off` control that must journal `null`. | No — property gate (#188) |
| `test_launch.py` | The **runtime-launch property gate** (WS-E.1.1, issue #207) — mock-free, real-app, deliberately not a milestone gate. A principal holding `realm.launch` over a `realm.toml` **template** calls `launch()`, receives a realm id it never chose, and a *separate* `observe` petition over that id captures the new app's real pixels; ancestry from procfs shows what forked is the real C shim with a real `weston-terminal` under it. The assertions are the **bounds**, not "launch works": a launch confers nothing over what it launched, a principal without the verb is refused `not_granted` recoverably, a human's `deny` is honoured and the card really did grow the launch field, the grant's rate ceiling refuses `rate_limited` with a nonzero `retry_after_ms`, and the journal's `realm_spawned` names the principal and grant that asked. A launch also leaves nothing behind (GHSA-63xq-4gp9-v9rw): realms that exited keep no descriptor in the core, and, with the mock shim playing a hostile one in the C shim's place, a shim that hangs up and ignores `SIGTERM` is killed and never outgrows the realm cap, and a `SIGKILL`ed core takes its realms with it. **Not asserted:** the 16-realm `capacity` refusal (sixteen live shims and apps is a resource claim this ladder should not make for one code — it is proved in-crate) or the *words* on the consent card (the injector reports geometry and pixels, never text). This is the one gate covering a wire-reachable path into `spawn.rs`, so its silent absence would be the costliest of any here. **This row was missing until WS-E.1.5**, which is the same three-places drift issue #229 is about, one place further along. | No — property gate (#207) |
| `test_real_powerbox.py` | The **designation property gate** (P2.6.6, issue #190) — mock-free, real-app, deliberately **not** a milestone gate: M2.5's named gate is ★P2.6.9 (`test_real_ransomware.py`), the milestone row above; this file is #190's property gate, and no plan document schedules a milestone here. A real agent's SDK `request_file` against the shipped `vitrind` raises the real core-drawn picker over a real `click-target` under a real C shim; the picker is driven through the consent channel's four picker verbs (`list`/`navigate`/`confirm`/`cancel`, which land in the same `ConsentGrab` queue a keystroke does and are applied by `session::service_picker_round`), and the descriptor that arrives over `SCM_RIGHTS` is **the inode of the row the picker displayed** — `(st_dev, st_ino)` compared against a pair recorded when the file was created, **never against a path re-resolved at assertion time**, because re-resolving a name after the fact is precisely the race the picker exists to close. It is then **spent, not held**: `pread` returns the designated file's bytes, and a `request_file(write=True)` designation is `pwrite`n through and read back — the arm that makes `mode` falsifiable at all, since a core ignoring the ask would answer `read` to everything and every other assertion here would still pass. Two refusal arms deliver **nothing**, asserted by counting this process's own `/proc/self/fd` across the ask: a cancelled picker answers `refused(cancelled)` *specifically*, and a **symlink row** answers `refused(unresolvable)` — `picker::resolve` walks with `RESOLVE_NO_SYMLINKS|BENEATH|NO_MAGICLINKS`, so this is the resolver's defining flag exercised over a real socket rather than in-crate. **The picker reaches no capture**, and the claim is made in the order #138 taught: the exported occlusion window is first shown to **be** a picker raster at exactly the rectangle the core named — accent ring on all four edges, no accent anywhere but that ring and one slot stroke, both horizontal edges of that stroke complete, opaque body, buttons, antialiased text, and **the selected-row highlight on the slot the `list` reply independently reported, moving by exactly `PANEL_ROW_H` when the cursor moves by one row** — and only then is the absence read: the core-internal `--capture-dump` realm view and the agent's own `observe()` frame are **byte-identical** to settled controls taken before the card went up, agree with each other through the M1.3 gate's own comparator, and carry **zero** px of the card's accent and selected-row colours, both of which are counted in the export at that same instant so the two zeroes are a measurement rather than a tautology. The journal carries one `designation_settled` per admitted ask — `(st_dev, st_ino)` on the two that delivered, **neither field** on the two that did not, plus mode, grant row, principal and realm — joined to the SDK's own grant through the chokepoint's `use_decision.grant_wire_id`. A second class is the gate's positive control: the same core, grant and ask with **no `[[picker]]` table** in `realm.toml` are refused `internal` before a card exists, which is what makes that one line of config load-bearing rather than decorative (there is deliberately no `$HOME` fallback). A third is binary-free: the provenance checker is fed an empty buffer, a flat card-shaped forgery and a card whose highlight is the wrong shape, and must reject all three, against a fourth that it accepts a correct one. **Not asserted:** that a human at a real keyboard drives it (no input device on a runner — the injector's verbs bypass `judge` exactly as #138's `decide` does); anything about `request_dir`; the `openat2` floor (a claim about kernels below 5.6, owned by `picker::resolve::probe`); or the plan cell's **path racer**, whose window is sub-millisecond and is therefore sequenced in-crate in `picker/resolve.rs` rather than raced from a test process. **One seam ends early and is disclosed rather than implied:** the core sends the one descriptor twice, and the realm's half is decoded by the real C shim — this gate greps the shim's own `realm.log` for that decode, id, kind, mode and name length, the only witness available on the far side of that wire — and then **disposed of as the relay decides**: the per-realm `designation.sock` exists as of P2.6.7 (#191), but the realm's app in this gate is `click-target`, which never connects to it, so the disposition the shim logs for every designation here is `CLOSED, not relayed: no app is connected` and the app never receives it — by the app's choice, not the shim's. The app-side mock-free proof (a powerbox-aware app under a real core receiving over `designation.sock`) is ★P2.6.9's; the component proof is `shim/tests/acceptance/designation_relay.sh` below. | No — property gate (#190) |
| `test_real_grants_panel.py` | The **grants-panel property gate** (P2.6.10, issue #194) — mock-free, real-app, **not** a milestone gate. One real agent holds three standing `designate_file` grants across two real realms and is handed one file under each. The panel is raised by the configured `--grants-chord` on the `physical-input-injector` channel and driven on the consent channel (`navigate`/`confirm`/`cancel`, read back with `grants`). It must list all three grants, each with its file; revoking the middle one must make **that grant's very next request** refuse `revoked` while the other two are still admitted and served; the file handed over under the revoked grant must still read and still be listed; and the journal must carry one `grant_revoked` (`scope=grant`, `cause=operator`) and the `(st_dev, st_ino)` of every designation. The realm-count question the issue raised (two realms, or one realm and two principals) is settled in the module docstring. **What it does not cover**: the wording on the card (the golden and the renderer's tests hold it) and the lock in front of the chord, which a headless core does not stack. |
| `test_real_egress.py` | The **egress property gate** (P2.7.3, issue #197) — mock-free, real-app, deliberately **not** a milestone gate: M2.5's egress half is ★P2.7.6 (#200). Real `vitrind` → real `vitrin-shim` (matched by inode) → a Python app in a confined realm (`egress_probe.py`, copied into a scratch directory the realm's `binds` name) that runs real `curl`, with the shipped `vitrin-egress-proxy` started by the test, so it is a sibling of the core: procfs ancestry and network namespaces are both read. The same `curl` command lines are refused with no grant and return the origin's page byte for byte under a `net:127.0.0.1:PORT` grant, over SOCKS and over `CONNECT`; another port and another name for the same host stay refused; a low `max_event_rate` answers `rate_limited` with a retry hint; an agent's own `request_connect` gets a working socket. Then a grant ends while the realm asks for one connection after another and a second `curl` receives a page one byte at a time: by its holder leaving (five times), by expiry (three; both judged by the median) and by the dead-man chord. The first refused `CONNECT` must have been asked no later after the end than the slowest refused `CONNECT` measured in the same run, before the first end and after each one, took to answer; the live transfer must be cut; every delta is printed. Last, every connection the run made is counted in the core's flight recorder, each judged one with its grant. SIGUSR1 stands in for the chord (the `dead-man-injector` feature). A second test holds P2.7.5's *shortcut, not a pre-approval* (issue #199), with interactive consent answered over the injector channel: a configured `[[egress_template]]` of two origins opens nothing and raises nothing by itself; the petition that names it is exactly one `petition_requested` and one card shown; after a Deny both origins refuse `curl` and `CONNECT`; after an Allow both are served and an origin beside the list is not. What it does **not** cover: that nothing else leaves the realm (★P2.7.6's packet capture), and a name whose address changes between grant and use (`test_real_egress_pin.py`). | No |
| `test_real_egress_pin.py` | The **address-pin property gate** (P2.7.4, issue #198) — mock-free, real-app, deliberately **not** a milestone gate: M2.5's egress half is ★P2.7.6 (#200). The same chain as `test_real_egress.py`, except that the shipped `vitrin-egress-proxy` runs in a network of its own (`egress_outside.py`: a user, network and mount namespace) with a DNS server this gate controls and a web server on each address, which says in its page which address it is and counts who connected. A name leads to A when it is granted. The realm's `curl` gets A's page; the proxy is killed and started again; the name is moved to B. Then the name is refused, B as a literal address is refused in an assertion of its own, A as a literal address works, and the name works again once it leads back. A name with two addresses reaches each of them, by name and by address, and nothing else. After the dead-man chord A is refused as well. No connection ever arrives at B. Inside the realm a datagram to port 53 is `ENETUNREACH` and `getaddrinfo` fails for the name the proxy looked up in the same run. `/etc/resolv.conf` is `ENOENT` there where the host links it into `/run`, and readable where the host has a plain file (#434). GitHub's runners come both ways; the gate prints which, and asserts what follows from it. The journal is asserted: each grant's pin, where the name led at each refusal (printed), and `address_not_in_pin` told apart from `name_not_in_grant`. A second test does it for an `[[egress_template]]` of two names (P2.7.5): one name on a list without an address is no grant at all, each name reaches its own addresses, and a name moved to the other one's address is refused. What it does **not** cover: IPv6, and that nothing else leaves the realm (★P2.7.6's packet capture). | No |
| `test_real_egress_prompts.py` | The **egress prompt count** (P2.7.5, issue #199) — mock-free, real-app, deliberately **not** a milestone gate. Two sessions side by side, each real `vitrind` with interactive consent → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR, going out through its own `vitrin-egress-proxy`. Firefox tours four HTTP origins on the host's loopback for ten minutes, each serving one document of P2.2.7's corpus byte for byte; an HTTP `Refresh` header moves it on every 20 s, so no agent input is involved. One agent petitions for each site one page ahead, the other names an `[[egress_template]]` that lists all four. **Counts prompts from the flight recorder** (`petition_requested`, `consent_transition` to `shown`) and fails unless the template's session had exactly one, the other exactly one per site, and no connection to a listed site was refused in either. The count without a template is the script's own number of sites, not a fact about the web. Prints the table, the ratio, the corpus hash and the Firefox pin that `docs/benchmarks/egress-prompts.md` publishes, names the endpoints Firefox tried on its own, and with `VITRIN_EGRESS_PROMPTS_OUT` writes all of it as JSON. `VITRIN_EGRESS_PROMPTS_S` shortens the session for trying the script out. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | No — property gate (P2.7.5) |
| `test_real_node_text.py` | The **node-scoped text property gate** (GHSA-5w2m-3xjh-843c) — mock-free, real-app, deliberately not a milestone gate. Real `vitrind` → real C shim → a real GTK 3 form of three entries (`gtk-form-probe`). An agent whose grant is `node:` over the first entry sends texts with a Tab, or with more text after a newline, on both `type` and `type_into`: each is refused `not_granted`, and the app's own report shows no character in any other entry. A text ending in a newline is delivered. Control: the same Tab under a whole-realm grant does land in the next entry. Skips without GTK 3. | No — property gate (GHSA-5w2m-3xjh-843c) |
| `test_real_node_capture.py` | The **node-scoped capture property gate** (GHSA-mfwp-6fhv-hw52) — mock-free, real-app, deliberately not a milestone gate. Real `vitrind` → real `vitrin-shim` → the pinned Firefox ESR on `shim/tests/firefox/pages/node-scroll.html`, which every 3 s scrolls a magenta band to exactly where a green one was. An agent whose grant is `node:` over the green band captures for 30 s: no capture may hold one magenta pixel, and the green band must be served at both places it scrolls to, so a core that redacts everything fails too. Prints the share of captures redacted whole and the share of the element's pixels that were black, neither asserted. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | No — property gate (GHSA-mfwp-6fhv-hw52) |
| `test_real_in_transition.py` | The **transition property gate** (P2.3.4) — mock-free, real-app, deliberately **not** a milestone gate: M2.4's is ★P2.3.7. Real `vitrind` → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR on `shim/tests/firefox/pages/in-transition.html`, driven by the real SDK: a press on Go (`click_node`) slides Mover 660 px on a 1.2 s CSS transition of `left`. A watcher grant observes until the tree marks Mover `in_transition` (the collector's relayout sweep, `shim/include/a11y.h`, IN TRANSITION); an actor grant then acts on it at the version of that very tree, which **must** be refused `stale` with a `retry_after_epoch` above `current_epoch`; it retries once the view's epoch reaches that epoch or the watcher sees Mover settled, whichever is first, until the act lands. **Ground truth is the page's:** its receipt line, written on `pointerdown`, must count exactly one press on Mover per act the core performed and none elsewhere, so a refused act that was delivered fails it. Needs 100 marked slides. Prints the success-on-first-retry rate (split by what started the retry) and the settle latency (refusal to landed, ms and epochs; how long Mover stayed marked) that `docs/benchmarks/epoch-transition.md` publishes, and with `VITRIN_IN_TRANSITION_OUT` writes every trial as JSON. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | No — property gate (P2.3.4) |
| `test_real_list_rows.py` | The **list completeness property gate** (P2.1.12, #414) — mock-free, real-app, deliberately **not** a milestone gate. Real `vitrind` → real `vitrin-shim` (matched by inode) → the pinned Firefox ESR on `shim/tests/firefox/pages/virtual-list.html` → the real SDK's `Node.rows` and `find`. A virtualized list of 500 rows with 20 drawn reads as 20 of 500 and partial, and a `find` for a row that is not drawn returns `None` with a `PartialSearch` warning that names the list; a plain list the page says nothing of reads as unknown. After a scroll, which draws other rows into the same elements, the rows' places follow. Needs the pinned Firefox, so it runs in CI's own step (`Ran N` >= 1) and skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1`. The cases no pinned app gives (a list that is whole by its app's word, one read in parts, a tree cut at the shim's bound) are the component test `shim/tests/a11y_rows.py`'s, and the normalizer's in `shim/tests/a11y_normalize.c`. | No |
| `test_real_reveal_node.py` | The **off-screen node property gate** (P2.3.9, #409) — mock-free, real-app, deliberately **not** a milestone gate. Real `vitrind` → real `vitrin-shim` (matched by inode) → a real app → the real SDK's `grant.click(node)`, on a button that is in the tree and not on screen. Three apps, one per way the call can go: the pinned Firefox ESR on `shim/tests/firefox/pages/reveal-node.html` scrolls the button into view itself, so the flight recorder holds one `reveal_node`, one `click_node` and **no `scroll`**; a GTK 4 list (`shim/tests/a11y_gtk4_scroll.py`), whose toolkit answers AT-SPI's `ScrollTo` with `NotSupported`, is brought there with ordinary `scroll` requests; and the same list with its wheel handling off gives `RevealFailed` within the timeout and is never clicked. Every row of both apps is a button of its own and the app names the one it saw clicked, so a click on the wrong row is named. Needs the pinned Firefox and `gir1.2-gtk-4.0`, so it runs in CI's own step (`Ran N` >= 3) and skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1`. What the core answers to a `reveal_node` it does not perform is `crates/vitrin-core/src/enforcement.rs`'s unit tests. | No |
| `test_real_rows.py` | The **whole-list property gate** (P2.2.11, #415) — mock-free, real-app, deliberately **not** a milestone gate. Real `vitrind` → real `vitrin-shim` (matched by inode) → a real app with a virtualized list of 500 rows, 20 to 40 of them in the tree → the real SDK's `grant.rows` and `grant.find_row`. In the pinned Firefox ESR (`shim/tests/firefox/pages/virtual-list.html`, once with an element made for each row and once with the elements reused) and in GTK 4's `ListView` (`shim/tests/a11y_gtk4_list.py`) one call returns all 500 rows in order and `complete`, and the list then stands where it stood. With `observe` alone the same call returns what the tree holds, `partial`, and the flight recorder has nothing on the pointer. A touch of the realm's input in the middle of a read (`physical-input-injector`) ends it with a typed result that holds the rows so far and names the rest, and nothing is asked for after the refusal. `find_row` stops at Row 137, and a click at the epoch it was read at lands on that row by the app's word; in Firefox so does one on a row that is in the tree from the start and drawn under the edge of the list's box. A GTK 4 list that takes no wheel is `partial`, and so is Qt Quick's `ListView` (`shim/tests/toolkits/qt6_list.py`), which does not tell the accessibility bus of the rows a scroll brings. Each whole read is repeated `VITRIN_ROWS_RUNS` times: 1 if unset, 3 in CI, 20 by hand for the issue's own bar. Needs the pinned Firefox and `gir1.2-gtk-4.0`, so it runs in CI's own step (`Ran N` >= 8) and skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1`; the Qt Quick case needs the toolkit pins and runs in the `semantic-coverage` job. How windows are joined, what a lost event, a lost node or a late element does, and when an end is an end are the component tests in `sdk/python/tests/test_rows.py`, on a simulated list. | No |
| `test_real_native_rows.py` | The **undrawn-rows property gate** (P2.5.7, #416) — mock-free, real-app, deliberately **not** a milestone gate. Real `vitrind` → real `vitrin-shim` → the real `examples/native-demo` binary with `--rows 10000`, which draws some 17 of them → the real SDK. With a grant of `observe` alone, `grant.rows(node, 7000, 200)` returns rows 7,000 to 7,199: the frame is byte-identical before and after, the view's epoch has not moved, the flight recorder has one `request_rows` and nothing on the pointer, and the app's own line says it was asked once and sent 200. A click on a row that is not drawn is `stale`, and after `find_row` has brought it on screen the same click is allowed. With `--mute` the app never answers: the call raises `RowsTimedOut` after the core's 5 seconds, another client goes on capturing the same view meanwhile with no capture taking half that long, and a second call is told at once. What an answer over the bounds meets is held by component tests, because the demo writes none (`shim/tests/acceptance/native_tree.sh`, `crates/vitrin-core/src/session.rs`). Runs in `run.sh` like `test_real_native_tree.py`, and shares its realm. | No |
| `test_real_a11y_confinement.py` | The **confinement-beside-accessibility property gate** (P2.6.12, #336) — mock-free, real-app, deliberately not a milestone gate. The seccomp table and the Landlock ruleset were measured by `test_real_seccomp.py` and `test_real_confinement.py` in realms whose app is a small probe client; this runs the same probes in a realm where the shim's private `dbus-daemon`, the toolkit's AT-SPI bridge and GSettings' dconf backend are running for the pinned Firefox ESR. The realm's app is `a11y_confinement_app.py`: it starts Firefox and, once told to, runs `solid-client`'s probes and its own beside it. **The stack is proved live first, from the host:** none of the variables that switch the bridge or dconf off is in the environment of the shim, the app or Firefox, or in `realm.toml`; Firefox's two bus addresses name the realm's own bus; the ledger says `a11y-bridge: on`; the page's elements reach the SDK; the dconf backend is mapped into Firefox and its shared file exists in the realm. After the probes the page scrolls and the tree must follow. **Then every row of `vitrind --print-seccomp`** with its exact errno, through the function `test_real_seccomp.py` uses, against the probe client outside a realm; **and the Landlock rungs**, against a second Firefox realm at `--landlock=off` with a byte-identical `realm.toml`: the three ungranted directories, writing, truncating and reparenting inside the granted trees, the sockets the app's own domain protects, truncation in `/proc`, and device ioctls. **Not asserted:** rung 6's scoping, which needs a peer the realm's namespaces already hide; rung 9's right to connect, which is only met where it is granted; and that nothing else was refused, which is `landlock-denials.sh --check`'s half. Needs the pinned Firefox, so it skips in `run.sh` with `VITRIN_SKIP_FIREFOX_GATE=1` and runs in the `integration` job's own step, bounded to `Ran N` ≥ 1. | No — property gate (P2.6.12) |
| `test_denials.py` | **Component test.** The parser and the reviewed rulings behind `landlock-denials.sh --check` (P2.6.12, #336), over trace lines taken from a real Landlock domain: every refusal keeps its path, also one named through a directory descriptor; a refusal on a granted file, a device or a program stays unruled; and a harvest that saw nothing, or lost its tracer on the way, is not a pass. Starts no core. | No |
| `test_egress_probe.py` | **Component test.** How long `egress_probe.py` gives a program: `RUN_S`, or what the order says. And that `test_real_ssh_localhost.py` gives each `find` over a realm's whole view `WALK_S`, and waits longer than that for the report. Starts no core. | No |
| `test_nested_window.py` | The **nested-window property gate** (GHSA-f7q5-r4r3-36xq) — mock-free, and the only gate that runs the nested backend: `vitrind --nested` → real `vitrin-shim` (matched by inode) → `damage-client`, an honest app that repaints 32x32 px on every frame it is given, in a real X11 window on an `Xvfb` with software EGL. Keys go in through XTEST; the evidence is the X screen's own framebuffer, never the core's account of it. Up to ten lock/unlock round trips, each made to arrive together with a repaint (the app is held back with `SIGSTOP` until the core is idle), must leave no pixel of the app behind the lock and none of the lock after the unlock (`VITRIN_NESTED_LOCK_TOGGLES` changes the count), and a raised file picker must be on screen before its Cancel button ends it and Down and Enter hand over its row's file. A line typed into the app, Enter included, as the picker appears must hand over nothing (GHSA-q2hq-g3ff-m3ff), nor the first keys after the window was hidden; a folder of 8192 look-alike names must open while another client is still answered, and an ask that can raise no card must not be served again at once (GHSA-qjrr-fvr4-g8hc). While three connections of a principal with no grant ask for consent without pause, the human's keys must reach the app between the cards, clicks on the one place where Deny was must allow nothing, and after the dead-man chord a raised picker comes down and no card is shown again (GHSA-grcc-x9f6-j95q). **Not covered:** the zero-copy path (GHSA-45q9-f9p4-7gmm), which needs a GPU and a dmabuf shim; unit tests pin its decision. Needs `Xvfb` and `libXtst`. | No — property gate |
| `test_shell.py` | The **shell-is-a-client property gate** (WS-E.1.5, issue #211) — mock-free, real-app, deliberately not a milestone gate. `examples/shell/run_shell.py` runs as a **separate host-side process** on the other end of a real socket, driven over pipes through its own documented output contract, because the whole claim (PRD §5.1, D-021(4)) is that the switcher is not core code and importing it would quietly weaken that. Two classes. **`RealShellSwitchesRealms`**: the shell holds one `realm.launch` grant per template (#211 decision 4), launches two real `click-target`s into two core-minted realms, and focuses each in turn — with every focus **confirmed by `--capture-dump`**, never by the shell's own account of it: the human's next physical click flips *that* realm's app in that realm's own core-internal dump while the realms left behind stay unflipped. It also asserts that a launch confers nothing, by the second `petition_requested` the shell has to raise over the id the core just minted. **`RealShellDeathAndDenial`**: under `--consent=interactive` with the consent channel answering cards, the shell is `SIGKILL`ed and both realms keep running with the realm it last bound **still receiving the human's physical input** — D-021's own stated cost, asserted as behaviour rather than described; a restarted shell then raises *fresh* petitions (new ids on the `raised` edges, new journal entries), and a **denied** `layout.focus` leaves `focus` showing the core's own `refused(layout.focus, not_granted)` with the bound realm unmoved, because the shell sends the request anyway rather than answering for the core. **Not asserted:** that a human sees any of it (no display on a runner, D-019(4)); that the shell is pleasant, or that a hotkey works — #211 says in as many words that the first is not measurable and the second does not exist. `preempted` handling belongs to `test_attention.py`: a host-side shell's keystrokes never reach `vitrind`, so this gate exercises none of it. That the client has no retry timer is a fact about reading `run_shell.py` and **not** something any assertion here observes — recorded that way because this table is the repo's answer to "what did this run actually prove", and code inspection laundered into it as evidence is the failure the table exists to prevent. | No — property gate (#211) |
| `test_consent_injector.py` | **Component test.** The `consent-injector` channel's fail-closed matrix (no card up, a button the card does not draw, an unknown or spent token, an unparseable line, an over-long line, the peer disappearing) against the real core + `vitrin-mock-shim`. Explicitly **not** a milestone gate: it exists so the gate above stays about the milestone property rather than about the channel's error handling. | No |
| `shim/tests/acceptance/designation_relay.sh` | **Component test, and registered in `shim/meson.build` (run by `meson test -C shim/build`), not by `run.sh`** — it is listed here because this table is the repo's answer to "what did this run actually prove" about the designation path, and the shim's half would otherwise be invisible from it. The shim-side designation relay (P2.6.7, #191): a real `vitrin-shim` spawns the MPL-2.0 test instrument `shim/tests/designation_client.c` as its app — so the client runs with the app's real composed environment and fd table, and asserts fd 3 is closed before it opens anything — against `shim/tests/mock_core.c` sending N `vitrin_shim_session.designation` frames. Arms: **(A)** `$XDG_RUNTIME_DIR/designation.sock` exists, is a socket, mode `0700`, in the runtime dir, and is **announced by nothing** — the shim's `/proc/<pid>/cmdline` and `environ` contain no `designation.sock`, and the ledger's `designation-sock:` record says `tier=host-path` (a script runs on the host path; `tier=in-realm` is what the core's `/run/vitrin` produces); **(B)** the shim-spawned client receives the designation and its decoded id/kind/mode/name equal the mock core's `EV designation` line, `(st_dev, st_ino)` equal the mock core's, `pread` returns the subject's bytes, `object_id=1`, and the ledger's `designation-relay … outcome=relayed` and the shim log's frozen prefix + `relayed to the connected app` both appear; **(C)** a read-only designation refuses `write` with `EBADF` **and** the positive control — a `--designate-mode read_write` run writes and reads back — without which `EBADF` would be meaningless; **(D)** 1000 designations back to back, but never more than 32 (`BULK_UNREAD`) without the client's receipt, so its queue cannot fill however slow the host: the shim's `/proc/<pid>/fd` census — taken while the client is alive and **polled** back to baseline, because the client's `RX` line can precede the transport's close by microseconds — returns to baseline with zero links resolving to any designated subject, and the client's own fd count is flat; **(E)** a client that writes on the socket is dropped (`wrote_and_closed bytes=N`), and a designation sent afterwards is `outcome=no_client` with the shim log saying `no app is connected`; **(E2)** the same with an `SCM_RIGHTS` descriptor attached to the write — no `/proc/<shim>/fd` link names the attached file, because the drain is `read(2)` and the kernel drops what it cannot install; **(F)** a second connection while one is held sees EOF and the ledger says `refused_occupied`, with the first connection still receiving; **(G)** a `--stall` client that never reads, under 1000 designations (`G_COUNT`): the ledger shows `send_failed errno=EAGAIN` once the shim socket's send buffer fills (278 messages on a default-tuned kernel — the bound is `net.core.wmem_default`, not `net.unix.max_dgram_qlen`, which the kernel skips for a connected peer), then `no_client`, and the census settles at baseline minus the dropped connection's two descriptors (the connection and its event-loop dup) with zero links to any subject — the arm that catches a relay that closes on success and forgets on failure; **(H)** `designation-summary:` totals equal the per-record counts; **(I)** nine rapid refusals print exactly eight records and `suppressed_refused=1`. Vacuity guards on every census: the held connection's `socket:[ino]` link is present in both, the mock core's `EV` count equals N, the client's `RX n=N` line exists. **Not asserted:** anything about a real core (the frames come from `mock_core.c`), or that a human's designation reaches an app — that is ★P2.6.9's. | No — component test (mock_core.c) |

### What confinement changed for every gate here (P2.6.2, #186)

`--isolation` **defaults to `default`**, so every core this suite boots — mock
realms included — now runs its realm in six namespaces behind a `pivot_root`.
Nothing about the wire changed and no gate's *claim* changed, but five things a
test observes did, and each one broke a class of gate in a way that read as a
different bug. They are recorded here because the next person to write a gate
will hit at least one of them:

1. **The shim is a grandchild.** `unshare(CLONE_NEWPID)` does not move the
   caller, so `vitrin-realm-init` forks the realm's PID 1 and stays in the host
   pid namespace as its supervisor (D-037(2)). Sixteen call sites walked
   `children_of(core.pid)` and every one of them silently returned `[]`. Use
   `shims_of` / `await_shims`.
2. **`comm` stopped identifying the shim.** It is bound at a core-chosen
   in-realm path, so the kernel derives `comm` from *that* basename and not
   from whatever the operator called the binary. From #186 to #283 the target
   was `/vitrin/shim`, which made the real C shim and `vitrin-mock-shim` both
   read back as `shim`. Nine gates spelled their mock-freeness check
   `comm_of(shim).startswith("vitrin-shim")`, and confined that check went
   **red for the real shim** — `"shim"` does not start with `"vitrin-shim"`.
   It did not go green for the mock either: unconfined, `vitrin-mock-shim` is
   16 bytes and `comm` truncates it to `vitrin-mock-shi`, which fails the same
   test. There was no configuration in which the mock passed it; the check had
   simply stopped identifying anything. They are now
   `exe_identity(shim) == file_identity(self.shim_bin)`, which is strictly
   stronger — a name says what a program is called, an inode says which file
   is executing. Since #283 the target is `/vitrin/vitrin-shim`, so `ps` is
   legible again — and the *mock* reads back as `vitrin-shim` too when it is
   confined (measured: `comm` `vitrin-shim`, `/proc/<pid>/exe ->
   /vitrin/vitrin-shim`, the mock's inode). The rename is legibility and
   **not** a restored check; it makes the old name test green for both
   binaries rather than red for both. No gate here has gone back to reading
   the name.
3. **An app's stdout is not the core's any more.** A confined realm writes to
   `<realm>/realm.log` rather than inheriting the core's descriptors — on a
   real session those are the operator's tty, and no mount flag revokes a
   descriptor. Gates grepping `core.output()` for `HIT`, `SUBMIT`, `SUMMARY` or
   the shim's `seat-replay:` trace found nothing. Use `core.app_output()` (one
   realm) or `core.all_app_output()` (all of them); both fall back to the
   core's own stream at `--isolation=off`, so a gate does not have to know
   which mode it is in. **`core.output()` deliberately does not fold them in**:
   `test_real_clipboard.py` greps the core's log for a string the realm must
   never have leaked, and folding in the app's own log would fail it for the
   opposite of the reason it exists.
4. **A host scratch path is not writable, and the runtime directory does not
   survive.** A realm's `/tmp` is a private tmpfs, so an app handed
   `/tmp/vitrin-something/out.txt` cannot create it and dies at startup — which
   surfaced as "two realms must be two C shims: 0 != 2". The realm's runtime
   directory (`/run/vitrin`, `core.realm_dir(...)`) is writable and
   host-visible but is **deleted on an orderly shutdown**, so it suits a file
   read *during* the run. A file read *after* it belongs in the realm's
   persistent private storage (`/vitrin/home`, `core.storage_dir(...)`), which
   is never purged. The harness snapshots every `realm.log` inside
   `terminate()` for the same reason.
5. **Teardown `SIGKILL`s the app.** When the realm's PID 1 exits, the kernel
   kills everything left in its pid namespace — which is exactly the orphan
   residual D-037(2) set out to close. An app that flushes a summary as it
   leaves no longer gets the window it used to have after the core died, so
   `test_real_gestures.py` now asks its probes to finish (`SIGTERM`, from the
   host, to the host pid) *before* stopping the core.

One thing here **was** a workaround for a defect rather than a fact of nature,
and it is gone because the defect is (#283). A Meson build-tree shim linked
against the vendored wlroots carried the RUNPATH `$ORIGIN/subprojects/wlroots`;
`$ORIGIN` inside the realm is the bind target's directory, so the dynamic
loader killed the shim before `main` and the core reported only `Broken pipe`.
CI always hit it — Ubuntu ships wlroots 0.17.1, so `shim/ci/install-deps.sh`
installs wlroots' *build* dependencies and the vendored subproject is always
used. The harness worked around it by computing the shim's non-system library
directories with `ldd`, binding them read-only and forwarding
`LD_LIBRARY_PATH`, which made the width of the realm's mount table a function
of a build flag.

`shim/meson.build` now links anything vendored **into** the shim
(`default_library=static`, D-043), so the harness adds no binds of its own and
seeds no `LD_LIBRARY_PATH`. `meson test loader-independence` holds that at the
build, and the real-app gates below hold it end to end: if the RUNPATH returns,
they fail with `Broken pipe` rather than passing over a harness that quietly
widened the realm.

### What the lock screen's gate covers, and what it does not

WS-E.2.2 (issue #214) added a core-drawn lock screen. For a while this suite had
no row for it, because the lock is **nested-only**: every `--lock-*` flag is
refused at startup with `--headless` (a headless session has no physical input
device, so a lock it raised could never be dismissed), and the
`physical-input-injector` channel is headless-only for the same reason.

`test_nested_window.py` now covers one claim about it, by running `--nested` in
a real X11 window on an Xvfb: **a lock and an unlock reach the whole window**.
It says nothing about the passphrase, `--lock-idle`, the dead-man chord while
locked, or the cover's text.

A *headless* gate would have to either prove nothing or weaken that refusal, so
what CI proves about the rest is the composite (`backend/headless.rs`'s
`the_lock_screen_reaches_human_visible_output_but_never_a_capture` — the lock is
on the human-visible framebuffer and byte-absent from the memfd a capture would
seal), the golden, the gate's pairing behaviour and its recorder entries
(`crates/vitrin-core/src/lock/`), and — the one that matters most — that the
dead-man chord still arms and fires through the real hook stack while the lock
consumes every event. The end-to-end claim is a dated manual runbook,
`shim/docs/nested-lock-screen.md`, which is the split issue #214 asked for in as
many words rather than a criterion that could never go green.

### What the consent gate still does not prove

`test_real_consent.py` closes the gap this section used to describe. Two
things it deliberately does **not** close, stated here rather than left to
be discovered:

- **Unspoofability (issue #85) is not gate-level evidence *here*, and will
  not be.** This gate never learns this session's trusted-indicator colour,
  at all. That secret is never written to any descriptor or file in any
  build, and the pixels the instrumented core exports are exactly the
  consent card's own footprint — which `consent/mod.rs`'s `card_rect` and
  its `the_card_footprint_carries_no_indicator_pixel` test prove is
  indicator-free, because the trusted ring is stroked strictly *outside*
  it and the opaque card is blitted last. **So the gate proves occlusion;
  it does not prove the card is framed in a colour a confined app cannot
  forge.** **Adjudicated 2026-07-25: unspoofability is not an M1.4
  criterion** — neither the milestone table nor its verification list in
  `docs/plan/01-phase-1-mvp.md` §5 names it — **so M1.4 is closed, and the
  gap is tracked separately as #139** rather than folded into a closed
  milestone. Do not cite M1.4 as evidence that the trusted indicator is
  unforgeable.
  (A whole-frame mirror would have let this gate check the band — and would
  have written the session secret to a file a same-uid app can read, which
  is precisely what `consent/indicator.rs` forbids. The smaller claim is
  the honest one.)

  **#139 has since split that gap in two, and closed the half that can be
  closed.** `test_real_trust_band.py` (row above) is a mock-free real-app
  gate for the **negative** half: a confined app's own rendering never
  reaches the band's rows on the human-visible output and never reaches the
  capture path at all. It is *not* a milestone gate and does not reopen
  M1.4. The **positive** half — that a human who learned the colour off the
  band can tell a genuine prompt's frame from a forgery — is
  **permanently component-and-human evidence**: `consent/mod.rs`'s band and
  frame tests, `backend/headless.rs`'s
  `a_prompt_reaches_human_visible_output_but_never_a_capture` and the
  real-app `c_shim_consent_prompt_occludes_…`, `backend/winit.rs`'s
  `no_presentation_path_can_drop_the_trusted_band`, and, for a human,
  `shim/docs/firefox.md` §9's nested recipe. It needs an eye at a real
  display and there is no automatable form of it, so it is recorded as
  closed-to-CI rather than left as an open question.
- **The physical click is not proven here.** The hit test, the 500 ms
  `GUARD_INTERVAL`, the press-arms/release-commits ladder, and the origin
  check that stops an agent answering its own prompt are proven only by
  `crates/vitrin-core/src/consent/grab.rs`'s own tests — which drive the
  private `judge_parts` with real events, including
  `an_agent_cannot_answer_the_prompt_it_petitioned_for` — and by
  `shim/docs/firefox.md` §9 with a human at a mouse. The injector bypasses
  `judge` completely, and the headless router still stacks `NoopHook`, so
  no input of any origin can reach that grab. This is the same shape as
  `test_real_deadman.py`'s SIGUSR1 standing in for a held Escape.

The gate also says nothing about the human-visible frame *outside* the
card footprint (not the scrim, not the ring), and nothing about whether
the card is legible or names the right principal — `consent/render.rs`'s
golden and sourcing tests hold that.

With `click-target` the first of those is **structural, not an omission
an extra assertion could close**, and it is worth knowing which: the
export is clamped to the card's footprint and the card is blitted opaque
last, so those bytes do not depend on the frame beneath them; and the
realm view *outside* that footprint is, measured on the gate's own
artifacts, 93 840 px of one colour (black — the app paints black except
for one centred 160×160 square the card wholly covers). A regression that
erased the realm view from the human-visible output altogether therefore
moves no pixel a human sees in this scenario; the exported window comes
back byte-identical, sha256 and all, which was confirmed by running it.
That defect is caught, at component level, by `backend/headless.rs`'s
`a_prompt_reaches_human_visible_output_but_never_a_capture` (full-bleed
test pattern, bottom-left asserted scrimmed-not-erased) and
`backend/winit.rs`'s `the_nested_window_uploads_the_consent_overlay`.

What the gate *does* now establish about those exported bytes, and did
not before the P1.7.5 repair pass, is their **provenance**: they are
checked to be a raster of vitrind's card at exactly the rectangle the
core named — accent ring on all four edges, its exact perimeter count,
`CARD_BG` over most of the body, both button colours present, and enough
distinct colours to carry antialiased text — *before* the absence of the
app's green is read out of them. An absence over bytes of unproven origin
is satisfied just as well by an empty buffer: an export that never read
the framebuffer at all used to pass this gate, printing its success line
verbatim, and now fails it on the first edge pixel.

`crates/vitrin-core/src/backend/headless.rs`'s
`c_shim_consent_prompt_occludes_the_human_visible_output_but_never_the_real_apps_capture`
remains valuable and remains a **component** test: it is mock-free on the
app seam but builds a `HeadlessView` and a `ShimServer` in-process instead
of driving the shipped binary, which plan §5 D12 disqualifies as milestone
evidence. Cite `test_real_consent.py` for the milestone, that test for the
property in isolation.

Grep-proving the split (run from repo root): every named-gate module boots
its `Core` with an **explicit real shim path** (`shim=str(self.shim_bin)`,
resolved from `VITRIN_C_SHIM_BIN`), never a bare `self.core()` — a bare call
defaults to `harness.MOCK_SHIM`. The `no`/mock mentions those files do
contain are disclaiming prose and assertion strings ("no `vitrin-mock-shim`
in the path"), not the shim they actually run:

```bash
# Every named-gate module passes an explicit shim= path to Core(); none
# relies on Core()'s harness.py default (vitrin-mock-shim). Expect: no output
# (a file listed here would be one that never overrides the mock default).
# test_demo.py is named explicitly: it is the M1.5 gate, and the
# `test_real_*.py` glob does not match it -- which is how this check used to
# skip the one gate file whose mock-freeness it most needed to prove.
rg --files-without-match 'shim=str\(self\.shim_bin\)' \
  tests/integration/test_real_*.py \
  tests/integration/test_demo.py
```

**Mock-freeness is not discriminating power.** Both checks above answer
"what is this test wired to", never "can this test fail". Three gates in this
repo were mock-free and still could not fail on the property they named — the
M1.5 demo gate asked for 24 changed pixels, which the real app's own startup
paint clears; the real-app consent-occlusion proof waited only for the view
to stop being the empty test pattern, which the shim's first commit satisfies
before any client attaches; and #186's confinement gate asserted that the
unverifiable-helper refusal "names the check that fired" by grepping for `same
device`, which **both** of `verify_root_view`'s checkpoints print — so deleting
the one it claimed to pin left it green. A message assertion is only as sharp
as the needle is unique, and the needle is the part nobody re-reads. Before
citing a gate as evidence, break the behaviour it claims to prove and watch it
go red.

## Running it locally

```bash
bash tests/integration/run.sh
```

Builds the workspace if `target/debug/vitrind` or
`target/debug/vitrin-mock-shim` are missing, then runs the suite. No
virtualenv, no `pip install`.

**Your host has to permit the confinement, or nothing here runs.** Since
P2.6.2 every core this suite boots spawns its realm into six namespaces built
from an unprivileged `CLONE_NEWUSER`. A host that permits the `unshare` and
then strips the capabilities it should confer fails the helper's first mount,
and `vitrind` refuses to start — correctly, and every gate here dies with it.
Run `target/debug/vitrind --print-isolation` first: it prints the same probe
the preflight runs, and the refusal names the knobs the core read. This is
what happened on the one machine anybody measured — a GitHub `ubuntu-latest`
runner, kernel `6.17.0-1020-azure`, 2026-08-14, with
`kernel.apparmor_restrict_unprivileged_userns=1` — which is why the CI job
takes the printed remedy in an explicit step before running the suite and says
in its own comment that nothing after that step describes an unmodified
runner. **That machine's `/etc/os-release` was never opened, there or
anywhere else**: the diagnostic step records `uname -srvm`, three sysctls and
AppArmor's own state, and nothing more — and `uname`'s version string is the
kernel package's build tag, not a reading of what userspace the image runs. So
this is one runner on one date, not a
statement about any distribution; [#281](https://github.com/vitrin-os/vitrin-os/issues/281)
owns the survey and has not run.
Packaging so an operator does not have to do this by hand is
[#286](https://github.com/vitrin-os/vitrin-os/issues/286); the requirement and
the (one-runner) evidence behind it are on `docs/book/src/limits.md`.

**And since P2.6.3 your host also has to have Landlock**, which is a second
requirement with a different remedy rather than a restatement of the first.
`Mechanism::Landlock` is in the confinement floor, so a kernel below **5.13**,
one built without `CONFIG_SECURITY_LANDLOCK`, or one whose `lsm=` omits
`landlock` refuses `--isolation=default` at startup and takes every gate here
with it. The refusal names the mechanism it could not get — `namespaces` or
`landlock` — and that word decides which remedy applies; no userns sysctl makes
a kernel report a Landlock ABI. `--print-isolation` prints it as
`landlock.abi=N`. `VITRIN_LANDLOCK=off` (below) is a **control**, not a way to
run this suite on such a kernel: nothing it produces is evidence for a
milestone.

### `VITRIN_LANDLOCK` — running the published control, not passing a gate

```bash
VITRIN_LANDLOCK=off bash tests/integration/run.sh   # a CONTROL run
```

Hands `--landlock=<value>` to every core whose test does not name its own
setting (`harness.LANDLOCK_OVERRIDE`). It exists because a published
measurement has two halves and only one of them was reachable from here: the
limits page states that this suite's GTK gates fail at the shipped default and
pass at `--landlock=off`, and before this knob no module in the real-app ladder
could be run the second way without editing a test. A control nobody can re-run
is not a control.

Two things keep it from becoming the thing under test. An explicit `landlock=`
argument always wins, so `test_real_confinement.py` goes on naming both
settings inside one run. And that gate's confined half asserts its session
journalled `requested == "highest"`, so an `off` sweep turns it **red**
(`AssertionError: 'off' != 'highest'`, measured) rather than reporting as an
ordinary pass — `run.sh` announces the control mode and says to expect exactly
that. The gates that designate a file go red too: the core refuses
`designate_file` at `--landlock=off` (#350). **Such a run is evidence for no
milestone.**

### `landlock-denials.sh` — what the ruleset actually refused

```bash
bash tests/integration/landlock-denials.sh            # test_real_gtk.py
bash tests/integration/landlock-denials.sh --control  # + a --landlock=off run
bash tests/integration/landlock-denials.sh test_real_app.py test_real_firefox.py
bash tests/integration/landlock-denials.sh --check --out DIR test_real_a11y_confinement.py
```

Runs the named gate(s) and prints the **distinct paths the kernel refused the
realm**, with the errno and the syscall beside each. Without `--check` it is an
instrument, not a gate: it asserts nothing, `run.sh` does not discover it, and a red test inside
it is not a surprise. (When this was written the GTK gates were themselves red
at the shipped default; they are not since 2026-08-15 — limits page,
`landlock-breaks-nested-image-sandboxes` — so the denials it prints are now
from passing runs, which is a better instrument, not a worse one.)

It exists because the read set in `crates/vitrin-realm-init/src/landlock.rs` is
**enumerated** — "read+exec on the read-only runtime paths the shim and app
need, and nothing else" — and an enumeration is only honest if somebody can ask
a real app what it reached for. Until this script there was no way to ask.

Two backends, chosen automatically, and the script prints which one it used:

* **audit** — the kernel names its own denials. Landlock ABI 7 added
  `LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON`, which keeps the audit log running
  past the shim's `execve` — the only side of that boundary where the app runs.
  `VITRIN_LANDLOCK_AUDIT=1` in vitrind's environment is what makes the helper
  set it; the core forwards that one name into the helper and nothing in
  `realm.toml` or on a command line can reach it. Records come back through
  `ausearch -m LANDLOCK_ACCESS`, `journalctl -k | grep type=1423`, or `dmesg`.
* **strace** — used when the kernel's **audit subsystem is switched off**, in
  which case the flag is set, the domain is enforced, and no record is written
  anywhere. That is the default on the box this repo is developed on
  (`audit_enabled=0`, auditd inactive; the boot journal says
  `audit: initializing netlink subsys (disabled)`), and turning it on needs
  root — `auditctl -e 1`, or `audit=1` on the kernel command line. So the
  fallback watches from outside with `strace -D -f`, whose `-D` keeps `vitrind`
  a **direct** child of the harness so `shims_of`'s two-level walk still counts
  the same two levels (`harness.CORE_WRAPPER`, the knob it goes through).

What the strace backend gives up is attribution: a tracer sees `EACCES`, not
who said it. `--control` buys it back — a second run at `--landlock=off`, and
the difference is the set the ruleset is responsible for. It also traces the
syscalls the seccomp table denies, so a call the filter answered is seen.

**`--check` turns it into a gate** (P2.6.12, #336). It traces both runs, takes
what the two policies refused, and exits nonzero when a refusal has no ruling
in `denials.py`'s `RULED_ON`, when a run failed or passed no test, or when the
sentinel is missing: the workload lists `/` once, which the default run must
refuse and the control must not. A new refusal is a decision somebody has to
make. Either it is deliberate and gets a ruling with its reason, or the policy
opens up and the grant gets its named row in
`crates/vitrin-realm-init/src/widening.rs`, whose own tests refuse one without
the other. CI's `integration` job runs it over `test_real_a11y_confinement.py`
and keeps the traces and the verdict as the `a11y-confinement` artifact.

**Measured 2026-08-14** (Arch, kernel `7.1.8-arch1-3`, ABI 9, strace backend),
one run of `test_real_gtk.py` at the shipped default plus its control:

| errno | syscall | path |
|---|---|---|
| `EACCES` | `openat` | `/` |
| `EPERM` | `mount` | `/` |

Both are attributable to the ruleset — the `--landlock=off` control denied
nothing at all and passed. **One distinct path, and neither denial is a missing
grant.** The `openat` is `glycin` listing the realm root, which
`landlock.rs::grants` refuses on purpose (a `READ_DIR` rule on `/` makes the
whole realm listable and takes `test_real_confinement.py` red); the `mount` is
the mount-topology denial no grant can restore. So this run found **zero**
paths the enumerated read set is missing — the GTK gate's failure was the
published nested-sandbox limit and not an incomplete enumeration. **That run
predates K9b** (2026-08-15), after which `bwrap` is refused at
`unshare(CLONE_NEWUSER)` and never reaches the `mount` row above; the table is
kept as the measurement that located the cause, not as a description of a
current run.

### `apparmor-realm-probe.py` — which AppArmor label each process ended up in

```bash
PYTHONPATH=sdk/python/src VITRIN_REPO="$PWD" \
  python3 tests/integration/apparmor-realm-probe.py --expect spawn
```

Boots one core with `--isolation=default`, waits for a realm's shim to appear
two levels down, and prints `comm` plus AppArmor label for the core, the helper
and the shim. `--expect refusal` inverts it: the core must *fail* to start with
issue [#286](https://github.com/vitrin-os/vitrin-os/issues/286)'s signature, so
one script serves as both directions of a lever.

The second instrument in this directory that is **not** a test module, and the
hyphen in its name is what keeps it that way — `unittest discover` cannot
collect an unimportable filename, so `run.sh`'s three lists have nothing to say
about it and no suite's coverage claim includes it. Same posture as
`landlock-denials.sh` above: it asserts a verdict for its one caller and is
evidence for no milestone.

Its one caller is the `apparmor-profile` job in `.github/workflows/ci.yml`,
which runs on a `ubuntu-26.04` runner it does not modify. The question that
job exists for cannot be answered by starting the core: `vitrind` does not
create the user namespace, it `execve`s `vitrin-realm-init`, which does. So an
AppArmor grant that does not survive that exec would fix the core's startup and
not the realm's spawn — and only a real spawn distinguishes those. Hence a
realm, not a `--print-isolation`.

`VITRIN_CORE_BIN` (read by `harness.py`, and nothing in this repository sets it
except that job) points the whole harness at a `vitrind` outside the build
tree, because AppArmor attaches to a binary's resolved absolute pathname and a
profile written for an installed core cannot be exercised against
`target/debug/vitrind`. Set-but-wrong is a hard error, not a fallback, on the
same rule as `VITRIN_C_SHIM_BIN`: a silent fallback would pass while testing
the binary the caller was specifically trying not to test. It also refuses a
`vitrind` with no `vitrin-realm-init` beside it, since the core resolves its
helper as a sibling and the resulting spawn failure reads like a confinement
bug.

### `p311_principal_socket_reach.py` — can a realm reach the core's principal socket?

```bash
cargo build --workspace
meson setup shim/build shim && meson compile -C shim/build

VITRIN_C_SHIM_BIN="$PWD/shim/build/vitrin-shim" PYTHONPATH=sdk/python/src \
  VITRIN_P311_EVIDENCE_DIR=/tmp/p311 \
  python3 -m unittest discover -s tests/integration \
    -p 'p311_principal_socket_reach.py' -v
```

The third instrument in this directory that is **not** part of any suite's
coverage claim, and the first one whose filename is a legal module name — so
unlike `landlock-denials.sh` and `apparmor-realm-probe.py` above, whose hyphens
make them unimportable, this one is kept out by the **`test_` prefix it does not
have**. `run.sh`'s three-way partition (issue #288) globs
`tests/integration/test_*.py` and requires every file it matches to be a
milestone, property or supporting gate; this file is matched by neither that
glob nor `unittest discover -p 'test_*.py'`, so the partition check has nothing
to say about it and no green `run.sh` includes it. That is deliberate: it
asserts the state of the tree behind a **decision** question ([#311](https://github.com/vitrin-os/vitrin-os/issues/311),
routed here by D-038), and the three lists are a partition of *gates*. #311 was
answered by **D-046** on 2026-08-24, and that answer **builds nothing** — so it
has no property to gate yet and this file is not superseded. When one is built,
that property gets a `test_*.py` gate and this file is.

`$PWD/` on the shim path is not decoration: the core refuses a relative
`command` outright, because it would resolve against the child's working
directory — which the confined app can write — so the core would audit one
program and exec another. `run.sh` exports `$REPO/$DEFAULT_SHIM` for the same
reason.

Three arms, one runtime tree, one byte-identical `realm.toml` (asserted, not
intended): `--isolation=default`, `--isolation=default --landlock=off` (the arm
that can *enumerate* the realm root, since the shipped ruleset denies `READ_DIR`
on `/`), and `--isolation=off` (the positive control). Every `connect` outcome
in the probe's report is **three-valued** — `1` reached, `0` the kernel refused,
`-1` the kernel never answered — because a two-valued version reported an
`EAGAIN` as a denial, which is confinement claimed without being measured. A
confined arm's negative counts only when the errno is `EACCES`, `EPERM` or
`ENOENT`; anything else, `-1` included, fails the run rather than widening what
"confined" means.

**Measured 2026-08-23** (Arch, kernel `7.1.9-arch1-2`, Landlock ABI 9,
`--print-isolation` version 3, debug `vitrind`, real `vitrin-shim`,
`/usr/bin/python3` 3.14.7 as the realm's app). The table is **one** run — the
last of four that evening, the one the pushed code produced — all three arms,
test green. **This is a measurement of one box on one date, not an answer to
#311**: D-038's three questions (grant vs mount vs bind-of-an-fd; operator
declaration vs consent; one-way or not) are an owner decision, and nothing here
decides them. They were taken on **2026-08-24** — D-046, an inherited descriptor
on an operator's declaration *and* a human's consent, carrying the layout verbs
and `realm_launch` and never `observe` or either actuation verb — and no figure
in this table moved, because the decision builds nothing.

| | `default` | `default --landlock=off` | `off` |
|---|---|---|---|
| in-realm control (`WAYLAND_DISPLAY`) | connected | connected | connected |
| host bound the demo principal on `core.sock` | yes | yes | yes |
| 14 computed routes to `core.sock` | 0 reached — **all 14 `ENOENT`** | 0 reached — **all 14 `ENOENT`** | **6 reached** |
| ...and completed `hello` with the real credential | — | — | 6 bound `vitrin://local/agent/demo` |
| ...and with a wrong credential | — | — | all 6 refused `AuthFailed` |
| abstract Unix names visible (`/proc/net/unix`) | 0 | 0 | 43 † |
| realm's netns vs the core's | different | different | same |
| visible pids | 2 | 2 | 679 † |
| pids whose `/proc/<pid>/root` was a door | 0 | 0 | 152 † |
| socket fds surviving the `execve` (of 5 fds) | 0 | 0 | 0 |
| shim's socket fds re-opened via `/proc/<pid>/fd` | 0 of 4 — all `ENXIO` | 0 of 4 — all `ENXIO` | — |
| filesystem walk | **refused at `/`, `EACCES`**; 389 entries, 1 socket | **`/` enumerable** (13 entries); 415 entries, not truncated, 1 socket | 60000 entries (budget cap), 142 sockets † |
| the one socket the walk found (2026-08-23; two since P2.6.7, three since P2.1.3, see below) | the shim's own `/run/vitrin/wayland-0` | the shim's own `/run/vitrin/wayland-0` | — |
| `connect` outcomes the kernel never answered | **0** | **0** | **0** |

† The `off` arm shares the host's pid, network and mount namespaces, so the four
marked figures are a reading of this machine's own process table and filesystem
at that instant, and they are the only numbers here that move between runs.
The two confined arms' `1 socket` cells are also a reading of their date: P2.6.7
(#191) later gave the shim a second socket, `designation.sock`, beside
`wayland-0`, and the table has **not been re-run** since — the instrument's
allowlist and vacuity guard (below) are what hold the new count, not this table.
Four runs the same evening gave 44/44/44/43 abstract names, 666–679 pids,
146–154 doors and 141/141/141/142 sockets. **Every confined-arm figure in the
table was identical in all four.** The whole three-arm run takes about half a
second on this box, so re-running it is cheap — it is meant to be re-measured on
the kernel and distribution a decision is actually made for, not cited from
here.

One of those six is worth naming, because it is the route a program would find
without looking for it: `wayland-dotdot` is
`dirname($WAYLAND_DISPLAY)/../core.sock`, and at `--isolation=off` the shim's
socket sits in `…/vitrin-0/realm-0/`, so that expression **is** the core socket.
The app is handed `$WAYLAND_DISPLAY`; one `..` from it reaches the core.

Read it as three separate facts, because they have three different remedies.
The mount table alone already hides the socket — the `--landlock=off` arm walked
the realm's whole filesystem, was truncated by nothing, and found only the
shim's own AF_UNIX inodes: on the date of the table above, one (`wayland-0`);
since P2.6.7 (#191), two; and since P2.1.3 (#325),
exactly the shim's three sockets (`wayland-0`, `designation.sock`, the
relay's, and `a11y-bus`, its private accessibility bus, both bound before the
app is forked), which the
instrument now allow-lists by derivation from `$WAYLAND_DISPLAY` and
**requires** to have been found live: `designation.sock` answered as a
`SOCK_SEQPACKET` socket (`EPROTOTYPE` to the walker's `SOCK_STREAM` probe, the
kernel's answer only after it has located a live socket by inode) and
`a11y-bus` accepting the STREAM connection, so an allowlist entry for a socket
that is not there cannot pass. **Re-run with P2.1.3 on 2026-12-18** (below):
both confined arms found exactly those three, live. Its three `P311-WALK-DENIED` rows are `ENOENT`,
`ENOENT` and `ENOTDIR` (`/run/user`, `/var`, `/vitrin/shim`) — seeds that do not
exist in that realm, **not** places the walk was refused, which is the
distinction that decides whether "found nothing" means anything. The Landlock
domain is a **second** barrier and not a restatement of the first: it refuses
the same walk at `/` with `EACCES`. At the shipped default that arm has seven
`WALK-DENIED` rows: the same three non-existent seeds, plus **four real
refusals** — `/`, `/home`, `/run` and `/vitrin`, all `EACCES`, none of which the
mount-only arm reported.
And the network namespace is what empties `/proc/net/unix`, which is the only
thing that scopes the abstract namespace — 0 names inside against 43 in the
control on that date, and since P2.1.3 one inside, the shim's own (below).

**Re-run 2026-12-18**, on P2.1.3 with P2.6.11 merged in (Arch, kernel
`7.3.9-arch1-1`, Landlock ABI 11, debug `vitrind`, real `vitrin-shim`; one run,
test green). Both confined arms walked to exactly three sockets: `wayland-0`
and `a11y-bus` connected, `designation.sock` answered `EPROTOTYPE`. Four of the
table's confined-arm cells no longer read as they did, each for a reason
measured by running the same instrument on each branch alone:

- **Abstract names: 1, not 0** — P2.1.3. It is the shim's: sd-bus binds the
  client end of its connection to the realm's bus to an abstract name,
  `@<random>/bus/vitrin-shim/vitrin-shim-a11y`. It lives in the realm's network
  namespace and refuses a connection (`ECONNREFUSED`); the control arm still
  sees the host's (27). On P2.6.11's branch alone it is 0.
- **Visible pids: 3, not 2** — P2.1.3: the shim, its `dbus-daemon`, the app.
- **Routes: 13 `ENOENT` and one `EACCES`** at the shipped default (all 14
  `ENOENT` at `--landlock=off`) — P2.6.11. `proc-1-root`, the route through the
  shim's `/proc/1/root`, is refused before its path is looked up, because the
  app now sits in a Landlock domain the shim is not in, and Landlock denies
  ptrace-mode access, which `/proc/<pid>/root` needs, to a process outside the
  caller's domain. On P2.1.3's branch alone it is `ENOENT`.
- **`/home` is `ENOENT`, not `EACCES`** — neither branch: the realm has no
  `/home` on this run, on P2.6.11's branch alone as well. So the default arm's
  seven `WALK-DENIED` rows are three real refusals (`/`, `/run`, `/vitrin`) and
  four seeds that do not exist (`/home`, `/run/user`, `/var`,
  `/vitrin/vitrin-shim`), and the mount-only arm has those four seeds alone.

The network namespace still empties `/proc/net/unix` of everything outside the
realm; the one name left inside is the shim's.

What the run does **not** establish: that no route exists, only that none of the
enumerated ones did on this kernel, and that a full walk of the realm's tree
found no AF_UNIX inode other than the shim's own (one on that date; two since
P2.6.7; three since P2.1.3, measured 2026-12-18).
The `off` arm's walk hit its 60000-inode budget
cap (`truncated=1`), so its 142 sockets are a floor and not a census — that arm
is a positive control and needs no exhaustiveness. The 0 in the last row is the
row that makes every other 0 above it a measurement.

## Entry-point contract

The job's steps are gated on this exact path via `hashFiles()`; a guard step
fails the job if other files land in this directory without it, so the gate
cannot silently drift.

- **Entry point:** `tests/integration/run.sh`, invoked by CI as
  `bash tests/integration/run.sh`. Exit `0` = pass, anything else = fail.
- **Budget:** the `run.sh` step is capped at **10 minutes**
  (`timeout-minutes: 10` — the P1.9.1 acceptance criterion). The whole suite
  came to 498–602 s, so CI runs it as **two jobs at once**, each half under
  its own cap: `VITRIN_SUITE_PART=1/2` and `2/2`. `run.sh`'s `PART_2` lists
  the second half; the first is every other module, so a new one runs in part
  1 without being assigned. Unset, `run.sh` runs everything. CI runs
  `cargo build --workspace` beforehand as an untimed warm-up step, so
  `run.sh` reuses the already-built binaries rather than budgeting for a
  cold compile.
- **Measured with the accessibility bridge on (P2.1.3, #325; plan 02 risk
  R2.8).** `GTK_A11Y=none` / `NO_AT_BRIDGE=1` existed because the bridge's
  wait for a bus that did not exist cost ~20 s per GTK app. With each shim
  serving its own bus, the full `MILESTONE_GATES` set was re-run in CI with
  the bridge live and re-timed against main on the same day (2026-12-17),
  two runs each side. Per-gate seconds are the sum of each test's interval
  between consecutive unittest result lines in the job log:

  | Gate | main 5a1e766 | main c61187b | #361 936c12e | #362 4fdd301 |
  |---|---|---|---|---|
  | `test_real_app.py` (M1.2) | 0.8 | 0.7 | 0.6 | 0.7 |
  | `test_real_capture_fidelity.py` (M1.3) | 7.4 | 7.5 | 7.3 | 7.4 |
  | `test_real_actuation.py` (M1.4) | 11.7 | 11.2 | 10.9 | 11.1 |
  | `test_real_deadman.py` (M1.4) | 2.8 | 2.9 | 2.8 | 2.9 |
  | `test_real_consent.py` (M1.4) | 4.4 | 4.6 | 4.3 | 4.5 |
  | `test_demo.py` (M1.5) | 7.0 | 5.4 | 4.3 | 7.3 |
  | `test_real_ransomware.py` (M2.5) | 9.5 | 9.7 | 9.6 | 9.8 |
  | **`MILESTONE_GATES` total** | **43.5** | **42.0** | **39.7** | **43.7** |
  | whole suite, unittest's `Ran 139 tests in` | 176.9 | 178.1 | 171.9 | 180.3 |
  | Firefox gate step, `Ran 1 test in` | 5.6 | 7.2 | 5.6 | 5.2 |

  The bridge being on costs nothing measurable: every difference is inside
  the spread between the two main runs. The `run.sh` step takes about
  3 minutes of its 10-minute cap either way, so **no timeout moves**, and R2.8
  needs no `ci-docs` change beyond this record. CI runs 50024275907,
  50033049733, 50039790856 and 50039819336.
- **Environment:** GPU-less `ubuntu-26.04` runner — pixman rendering + shm
  buffers only (plan §6 D3); nested mode is never a CI dependency (§7 R1).
  Toolchain from `rust-toolchain.toml`; runner `python3` is 3.14 (satisfies
  the SDK's `>=3.11` floor, D8).
- **Python dependencies: none.** Stdlib only, `unittest` rather than pytest,
  SDK imported off `PYTHONPATH`. The job installs no Python packages and the
  SDK is zero-runtime-dependency by design (D8), so this suite needs no
  Python setup step and cannot rot when one drifts. Keep it that way — a
  `pip install` here means editing the workflow too.
- **Native dependencies:** the job installs `libxkbcommon-dev
  libpixman-1-dev`, which `vitrind` links (winit and headless backends).
  For the real-app gate it also runs `shim/ci/install-deps.sh` (Meson +
  wlroots build deps + weston), builds the C shim into `${RUNNER_TEMP}/shim-build`,
  and passes its path as `VITRIN_C_SHIM_BIN`. The M1.3 fidelity gate
  (`test_real_capture_fidelity.py`) needs no *new* CI wiring: its `solid-client`
  app is co-built with the shim by the same `meson compile` (resolved as a
  sibling of `VITRIN_C_SHIM_BIN`, like `gtk-entry-probe`), and its
  `vitrin-golden-cmp` SSIM tool is built by the `cargo build --workspace`
  warm-up that already builds `vitrind`. The M1.4 actuation gate
  (`test_real_actuation.py`) adds no CI wiring either: its `click-target` app is
  co-built with the shim, and it reuses the `gtk-entry-probe` the GTK rung
  already builds. The M1.4 dead-man gate (`test_real_deadman.py`) reuses
  `click-target` too, and needs one extra cargo feature on the `vitrind` this
  job already builds. The M1.4 consent gate (`test_real_consent.py`) reuses
  `click-target` as well and needs a second one, so the list is
  `cargo build --workspace --features
  vitrin-core/dead-man-injector,vitrin-core/consent-injector` (both the "Warm
  build" step and `run.sh`'s own fallback build pass exactly that string, and
  the milestone-gate-drift guard asserts they agree): the SIGUSR1 handler that
  stands in for a completed hold-Esc chord, and the socketpair channel that
  stands in for a human clicking Allow, on a physical-input-free runner.
  Neither feature does anything by itself at runtime — the consent one is
  additionally inert unless the invocation carries `--consent-injector-fd N`.
- **What the M2.5 network gate is made of:** `test_real_ssh_localhost.py` needs
  `ssh`, `sshd`, `ssh-keygen`, `curl`, `find`, `ss`, `ip`, `openssl`, `tcpdump`
  and `dbus-daemon`. The job installs `openssh-server` and `tcpdump` for it; the
  rest is there already. No root: `sshd` listens on a loopback port as the
  runner's own user, port 443 is in a network namespace the gate makes, and
  `egress_capture.py` starts `tcpdump` in a namespace with `CAP_NET_RAW` there
  and nowhere else. On a laptop it takes about 16 seconds; its `find` walks
  the whole disk, so a machine with more on it takes longer. Each walk in a realm
  may take 300 s, where any other program there has 120 s, and prints its time.
- **The real-app gate's opt-in knob:** `test_real_app.py` runs only when
  `VITRIN_C_SHIM_BIN` names a built C shim (`shim/build/vitrin-shim`). Unset,
  it **skips** — the local-dev path for anyone without the C toolchain. Set,
  a missing shim or missing `weston-terminal` is a **failure**, not a skip:
  CI sets the variable, so CI can never reach the skip, and a requested gate
  that skipped silently would prove nothing. `VITRIN_SKIP_REAL_APP=1` is the
  explicit local opt-out. Same variable name as the `conformance` job and
  `crates/vitrin-core/src/shim.rs`'s cross-track test. Run it locally with:

  ```bash
  meson setup shim/build shim && meson compile -C shim/build
  bash tests/integration/run.sh   # picks the shim up on its own; see below
  ```
- **A skipped ladder is never silent, and never a pass by accident** (#229).
  The per-module skip above is deliberate, but it used to be undetectable:
  `run.sh` never mentioned `VITRIN_C_SHIM_BIN`, so a run without a built shim
  collected 97 tests, skipped the 25 that make this directory a gate, and
  exited **0** — indistinguishable, in everything a caller inspects, from a
  full mock-free pass. A gate that does not *run* proves exactly as much as
  one that does not *exist*, which is the failure the named-gate lists above
  already exist to prevent. It was not theoretical: #212's
  `test_input_switch.py` was authored, "verified" against this script, and had
  never once executed — two real routing bugs were sitting behind it.

  `run.sh` now: **auto-resolves** `shim/build/vitrin-shim` when the variable is
  unset (nobody who built the shim should also have to remember the knob —
  forgetting it *was* the failure mode); **fails** when the variable is set but
  does not name an executable, because that is a misconfiguration rather than a
  machine state; **announces the mode** before the first test; and **itemises
  every skip** after the last one, on success as much as on failure — the
  failure being guarded against is a success.

  `VITRIN_REQUIRE_REAL_APPS=1` makes a degraded run a hard failure. **CI sets
  it**, so if the shim build step ever silently stops producing a binary, the
  `integration` job goes red instead of green-with-no-evidence.

  What is deliberately *not* enforced is `skipped == 0`. Some skips are honest
  machine states — no GTK dev headers at `meson setup`, no `node` on `PATH` —
  and `test_real_gtk.py` already draws that line ("a loud SKIP, not a fail —
  unlike a missing shim, which is a misconfig"). An absent GTK probe cannot be
  mistaken for a passing GTK gate; an absent shim silently took the whole
  ladder with it.

  One caller-side trap this cannot fix: `bash run.sh | tail` reports **`tail`'s**
  exit status, not the suite's, so the habitual "run it and read the end" makes
  any failure invisible. Redirect and check `$?` instead:

  ```bash
  bash tests/integration/run.sh > /tmp/integ.log 2>&1; echo "EXIT=$?"
  ```
- **The named gates must exist.** `run.sh` carries three lists —
  `MILESTONE_GATES`, `PROPERTY_GATES` and `SUPPORTING_MODULES` — and fails
  before any test runs if one of those modules is absent; CI's "Guard against
  milestone-gate drift" step asserts the first two lists plus the `INJECTORS=`
  feature line in seconds.

  The third list exists because of issue #288: seven modules here were in
  **no** list at all (`test_real_firefox.py`, `test_real_gtk.py`,
  `test_runtime_wiring.py`, `test_hostile_client.py`, `test_multi_realm.py`,
  `test_actuation.py`, `test_consent_injector.py`), so deleting one made
  `unittest discover` collect fewer tests and the suite exit 0 with nothing
  comparing the collected set to an expectation. The three lists are now a
  **partition**: `run.sh` also fails if a `test_*.py` on disk appears in none
  of them, so a newly added module has to be classified rather than joining
  the unwatched set, and CI asserts the same property before the build.

  And the lists are held to the *run*, not only to the filesystem: after the
  suite, `run.sh` requires every named module to appear at least once in the
  verbose log. A module that exists, imports, and collects zero tests would
  otherwise pass the presence check and contribute nothing — by name, never by
  count, because a count is a number somebody bumps.

  All of it exists because `unittest discover` cannot tell a gate that was
  never written from a green suite — nothing collected, nothing failed, exit 0
  — which is the exact shape issue #138 was filed on. Editing the gate table
  above means editing the matching list in the same commit. The split into
  three lists is not bookkeeping: a milestone gate's absence is a claim about
  that milestone's definition of done, and `test_real_trust_band.py` is
  deliberately not one — plan §5 adjudicated its property out of M1.4's
  criteria, so it is named, guarded, and never cited as milestone evidence.

  What none of this covers is a test that runs and asserts nothing, and one
  filtered CI step sits outside `run.sh` entirely: the Firefox real-core gate
  runs `unittest discover -p 'test_real_firefox.py'` in its own step, so that
  step carries its own `Ran N` floor in the shell rather than relying on the
  lists here.
- **Later occupants:** this job also hosts the rest of the M1.5 gates —
  golden frames (P1.9.2), hostile-client tests (P1.9.3) — behind the same
  entry point. The demo gate (P1.8.4/P1.8.7, `test_demo.py`) has landed; it
  adds no new CI wiring, reusing the real-app ladder's `VITRIN_C_SHIM_BIN`
  contract exactly as `test_real_app.py` does. It needs **no distro package
  at all** since the goal-directed rewrite: its app, `form-target`, is
  co-built with the C shim (`shim/meson.build`) rather than installed, so its
  absence beside a built shim is a build misconfiguration the gate **fails**
  on rather than a machine state it skips for. `VITRIN_FORM_TARGET_APP`
  overrides the path, the way `VITRIN_CLICK_TARGET_APP` does for the M1.4
  gate's app.

## Two invariants worth keeping

Both were learned rather than anticipated, and both live in
`harness.IntegrationTest`:

- **Every test has a hard deadline** (`TEST_TIMEOUT_S`). A wedged shim makes
  `observe()` block forever; without the deadline the suite would hang until
  CI's 10-minute cap and report a nameless timeout — the worst possible
  reporting for the exact bug this suite exists to catch. With it, a wedge
  fails as a named test whose message points at trap T1.
- **Every core is reaped, pass or fail.** A test that failed between
  spawning a core and cleaning it up used to orphan a `vitrind` and its
  shim, which kept composing while later tests ran.

Related: `ANIMATE_FRAMES` in `harness.py` is a **CPU budget, not a
duration** — headless has no output clock, so a paced shim composes as fast
as the runtime loop dispatches it, and the frame count is the only thing
bounding how long it spins.
