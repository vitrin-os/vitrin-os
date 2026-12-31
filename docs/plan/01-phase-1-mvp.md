# Phase 1 — MVP slice (deep plan)

**Scope anchor:** [PRD](../PRD.md) §8 Phase 1 and §19 — trusted core in Rust+Smithay (nested + headless) · one Wayland shim (C+wlroots, one instance per app) · Firefox in a realm · agent client with a static identity · one grant (`observe + actuate.pointer + actuate.text`) · core-rendered consent · pixel capture + scoped input injection.

**Explicitly out of Phase 1:** semantic trees, epochs/CAS, network sessions, X11, multi-realm fleet, filesystem powerbox, credential wallet, provenance, signed-journal replay tooling, IME, motion synthesis beyond trivial interpolation.

**MVP object-model subset** (of PRD Doc 2 §3.1): `principal`, `realm` (exactly one, `realm-0` — **spent; see "A2, retired" in §1, which restates it rather than replacing it**), `surface`, `view` (implicit: one view = the realm's composited framebuffer), `actuator`, `grant`. Not in MVP: `scene`, `epoch`, and the signed `journal` of P6 — a plain structured event log ("flight recorder") is kept as a debugging aid and future journal seed (see the backward requirements below).

**Phase exit = milestone M1** in [00-roadmap.md](00-roadmap.md).

---

## 1. Exported-artifact contract (what later phases may depend on)

Phases 2–3 cite these as their Phase-1 dependencies; anything not listed here is an internal detail free to change.

- **A1 — Principal-facing protocol core:** connect/handshake, grant request/consent, surface observe, actuator inject. Consumed by every Phase-2 epic and by spec extraction (WS-A). **See "A1, restated" below, which is the standing export contract and restates this rather than replacing it.**
- **A2 — Realm spawn model:** shim fork, realm identity assigned at fork, spawn/sandbox skeleton. Consumed by E2.6/E2.7 (which extend the namespace setup) and E3.2/E3.3. **See "A2, retired" below — the model was replaced, not extended; the original is left standing there rather than rewritten.**
- **A3 — Grant table + consent surface.** Consumed by E2.6, E2.7, E3.7. **See "A3, restated" below — the consent surface is no longer a prompt, and E3.7 would design against one.**
- **A4 — Flight-recorder log** (journal seed). Consumed by E3.4 — see backward requirement B1.
- **A5 — Wayland shim** with buffer/input/damage paths. Consumed by E2.1 (the bridge lives inside it), E2.8, and as the template for E3.2.
- **A6 — Nested + headless output modes.** Consumed by E3.3 (fleet generalizes headless). **See "A6, restated" below — there are three backends now, and the third is not a fleet venue.**

### A1, A2, A3 and A6, restated

**REALIGNED 2026-08-25 BY D-047.** The six bullets above are the contract as it
was written before any of Phase 2 or WS-E ran. Four of them no longer describe
the system a later phase will find, and they are left standing anyway — a
contract quietly rewritten is a contract nobody can audit, which is the same
reason `02-phase-2-semantic-epochs.md` keeps the P2.6.3 row above its
correction. **This subsection is the standing export contract for A1, A2, A3 and
A6 from this date, and it restates them rather than replacing them.** A4, A5 and
both backward requirements are untouched. Nothing below is a new decision:
**D-047** decision 1 gives WS-E its own numbered **E-series** export block in
[14-workstream-session-mode.md](14-workstream-session-mode.md), and what follows
only says which side of that line each Phase-1 artifact falls on.

**A1, restated — four surfaces were exported; sixteen interfaces are what a later
phase finds.** Connect/handshake, grant request/consent, surface observe and
actuator inject are all still there and all still A1's, and P1.1.1's eleven
interfaces are still the shape they arrive in. But `protocol/vitrin-v0.xml` now
defines **16** interfaces, and the five beyond P1.1.1's list are not A1's to
export:

- `vitrin_launcher`, `vitrin_layout_focus` and `vitrin_layout_arrange` are the
  three verbs WS-E served (D-047 decision 1 counts them among its deliverables
  as "three served verbs with their facets");
  the layout pair is **D-018**'s decision, enforcement landed early for the
  nested single-output case by **D-022**. Exported by the **E-series**, not
  here.
- `vitrin_powerbox` and `vitrin_egress` are E2.6's and E2.7's, exported by **C5**
  in [02-phase-2-semantic-epochs.md](02-phase-2-semantic-epochs.md) §1.
  D-047 additionally routes the fact that their two mint requests on
  `vitrin_grant` (`get_powerbox`, `get_egress`) are defined at the negotiated
  version with no dispatch arm, as a wire-conformance defect on shipped code
  rather than a planning matter — **that routing is discharged; see the block
  appended at the end of this A1 restatement, which restates this bullet rather
  than replacing it**. Read C5 for what they export; do not read A1.

Alongside them sits a `since="2"` vocabulary A1 never described and does not
own: the cross-realm clipboard's `request_selection`/`selection`/
`offer_selection` (**D-024**), `pointer_constraint`/`pointer_constraint_state`,
the four gesture events and `relative_motion` (**D-032**), `idle_inhibit`
(**D-042**) and `attention` (**D-023**). **What A1 exports is unchanged; what it
*enumerates* is now a subset, and a Phase-3 epic reading A1 as a description of
the wire is short by five interfaces and that whole vocabulary.** Read A1 for
the Phase-1 four, the E-series for the session-mode vocabulary, and C5 for the
powerbox and egress facets.

> **DISCHARGED 2026-08-27 BY [#322](https://github.com/vitrin-os/vitrin-os/issues/322).**
> The bullet above is accurate about what D-047 did — it routed the finding rather
> than deciding it, and that is history this block does not rewrite. What has stopped
> being true of the tree is the clause the routing quotes: `get_powerbox` (opcode 3)
> and `get_egress` (opcode 4) are **no longer** "defined at the negotiated version
> with no dispatch arm". Both reach an arm in
> `crates/vitrin-core/src/principal.rs` — `handle_get_powerbox` and
> `handle_get_egress` — and mint the structural facet the IDL describes: always
> legal, born inert, conferring nothing. The facets' own requests refuse
> `not_granted` recoverably instead of killing the connection.
>
> **The export routing this bullet exists for is unchanged.** `vitrin_powerbox` and
> `vitrin_egress` are still C5's and not A1's; both verbs are still served by
> nobody; and a Phase-3 epic reading A1 as a description of the wire is still short
> by five interfaces and that whole vocabulary. #322 fixed **grammar** on shipped
> code and moved no exported-artifact boundary. See "P2.7.2, the conformance clause
> discharged" in
> [02-phase-2-semantic-epochs.md](02-phase-2-semantic-epochs.md) for what C5's
> producing task still owes.

**A2, retired — the model was replaced, not extended.** A2 promised "shim fork,
realm identity assigned at fork, spawn/sandbox skeleton", consumed by E2.6/E2.7
"which extend the namespace setup". They did not extend it. **D-037** replaced
it, and the spawn path is now **core → `vitrin-realm-init` → shim → app**:

- `vitrin-realm-init` (`crates/vitrin-realm-init/`) is **a second trusted binary
  inside the TCB**. It `execve`s first and unshares itself, because the core
  cannot clone into namespaces while it keeps `std::process::Command` —
  D-037(1) records that as a deadlock, not a preference.
- It then forks: the supervisor stays in the host PID namespace and is the
  process the core's `Child` names, and its child is the realm's PID 1
  (D-037(2)).
- The core audits the result from outside before it commits — D-037(3),
  verbatim: *"`applied` is computed from what the kernel says about the child,
  never from the flag that was requested"*, with the spawn **refused** when
  `/proc/<pid>/ns/*` and `/proc/<pid>/root` cannot be read for both processes.

**What replaces A2, as a contract:** the confined spawn path is exported by
**C4**, with the limitations its realignment block in
[02-phase-2-semantic-epochs.md](02-phase-2-semantic-epochs.md) §1 carries; A2
exports only what survives of the Phase-1 skeleton — the socketpair placed at a
fixed descriptor, realm identity assigned at fork and never claimed, and the
`--isolation=off` path.
**The replacement's cost belongs here and not only in the decision log**, in
D-037's own words: *"A second trusted binary in the TCB, and two spawn paths
inside one file — which is exactly how a confinement claim rots, held apart only
by clause 3's verification."*

**And the MVP object model's `realm` (exactly one, `realm-0`) is spent.**
`crates/vitrin-core/src/realm.rs` sets `MAX_REALMS = 16`. `realm-0` is still
mandatory, but a session holds up to sixteen realms: a `realm.toml` carrying
more tables than that is refused at load, and `vitrin_launcher.launch` is
refused `capacity` once `RealmRegistry::capacity_used()` has reached the number.
Phase 3 plans against 16, not 1 — see E3.3's realigned block in
[03-phase-3-network-x11-fleet.md](03-phase-3-network-x11-fleet.md), which plans
a 50-realm box against it.

**A3, restated — the consent surface is permanent screen furniture, not a
prompt.** A3 is consumed by E2.6, E2.7 and **E3.7**, and E3.7 designing the
durable consent rungs against *a prompt that appears and goes away* would be
designing against a system that no longer exists. What A3 exports now:

- **The view is inset in every session, prompt or no prompt.**
  `crates/vitrin-core/src/view.rs`'s `ViewGeometry` reserves the trusted band's
  rows **always**, plus the status strip's height when the strip is on, and
  `usable()` — not the output size — is what `ShimServer::send_configure` tells
  the app it has. The same value feeds `Scene::compose`, the damage rectangle,
  the input router's `surface_local` and `dmabuf::human_visible_frame`.
- **A lock screen with a passphrase gate.** `crates/vitrin-core/src/lock/` —
  `gate.rs`, `passphrase.rs` (an Argon2id-stored passphrase, WS-E.2.2/#214) and
  its own renderer — is core-drawn chrome on the same stack and a second
  *modal* surface the consent ladder has to reason about. **D-025** already
  records that a locked screen does not suspend agent observation.
- **The prompt itself is unchanged**: `crates/vitrin-core/src/consent/` still
  renders it, still takes the exclusive input grab, still carries the
  per-session trusted indicator, and §5's unspoofability subsection remains the
  standing statement of what that is and is not evidence for.

**A6, restated — there are three backends, and the third is not a fleet venue.**
Nested and headless are both still there and still A6's
(`crates/vitrin-core/src/backend/winit.rs`, `backend/headless.rs`). The third is
`crates/vitrin-core/src/backend/drm.rs`: a real bare-metal DRM/KMS backend — mode
setting, a GBM swapchain, libinput, libseat — landed by WS-E.3.2/#218 behind the
**non-default** `drm-backend` cargo feature, and its own module docs call it
*"the third [`session::Presenter`]/[`session::RuntimeHost`] pair"*. It is
exported by the **E-series**, not by A6, and E3.3 must not read it as a third
fleet venue: **D-029** makes it drive exactly one output and **refuse to start
otherwise**, and on bare metal it composites the human's cursor itself — which
the IDL had said the core never does — because nobody else would. **A6's
contract to E3.3 is the headless backend, unchanged.**

### Backward requirements (placed on Phase 1 by Phase-2/3 planning)

- **B1 — Replay-ready log entries.** Flight-recorder entries carry observation digests (hash of each captured frame) and epoch-ready reference fields from day one, even though epochs don't exist yet. E3.4 (journal replay) is unbuildable retroactively if the MVP's records don't identify *what was observed*. Fields may be null-versioned; the schema slot must exist.
- **B2 — Physical-vs-emulated input distinction end-to-end.** The Phase-1 input pipeline tags every event's origin (physical device vs. agent actuator) and preserves the tag through core → shim → app delivery (the libei/EIS model, PRD Doc 2 §4.4). E3.7's physically-originated consent depends on this being structural, not bolted on.

---

## 2. Planned repository layout (documented now, created when Phase 1 begins)

```
vitrin-os/
├── Cargo.toml                      # [workspace] members = crates/*
├── rust-toolchain.toml             # pinned stable toolchain
├── docs/
│   ├── PRD.md
│   ├── plan/                       # this tree
│   └── protocol/                   # prose spec, one page per interface (spec-first; PRD §9 bus-factor mitigation)
├── protocol/
│   └── vitrin-v0.xml               # single IDL source of truth (Wayland-XML dialect — D1)
├── crates/
│   ├── vitrin-scanner/             # codegen: vitrin-v0.xml → Rust (core/SDK) + C header (shim)
│   ├── vitrin-protocol/            # generated message types + codec; no I/O
│   ├── vitrin-ipc/                 # Unix-socket transport: framing, SCM_RIGHTS, SO_PEERCRED, calloop glue
│   ├── vitrin-core/                # the TCB. binary: `vitrind`
│   │   └── src/{main.rs, comp/, capkernel/, grants/, identity/, input/, consent/, spawn/, capture/, log/}
│   ├── vitrin-sdk/                 # Rust client library (reference client; keeps the protocol honest)
│   └── xtask/                      # `cargo xtask codegen|bless|demo`
├── shim/                           # NOT in the Cargo workspace. C + wlroots, Meson build
│   ├── meson.build
│   ├── include/vitrin-protocol.h   # generated by vitrin-scanner (checked in, regenerated by xtask)
│   └── src/{main.c, compositor.c, upstream.c, seat.c, buffer.c}
├── sdk/
│   └── python/                     # `vitrin_os` package — pure-Python wire client (D8)
├── examples/
│   └── agent-demo/run_demo.py      # the Phase-1 demo agent
├── tests/
│   ├── integration/                # spawn vitrind headless, run scripted clients
│   ├── clients/input-echo/         # tiny Wayland test app logging every event it receives
│   └── golden/                     # reference frames for pixel assertions
└── .github/workflows/ci.yml
```

Layout rationale: the shim is deliberately outside the Cargo workspace (C+wlroots per PRD §17, Meson-built, glued via `xtask`/CI); `vitrin-protocol`/`vitrin-ipc` are separate crates so the codec is testable with zero I/O and the SDK doesn't link Smithay; one IDL file serves both the principal-facing and shim-facing protocols as distinct interfaces (same wire format, different authentication: handshake credential vs. inherited socketpair).

---

## 3. Epics and tasks

Task rows: ID · description · key decisions · dependencies · acceptance criteria.

### E1 — Protocol definition & codegen (P1.1)

The spec-first epic; everything else consumes its output.

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.1.1 | Write `protocol/vitrin-v0.xml`: interfaces `vitrin_handshake`, `vitrin_principal`, `vitrin_realm`, `vitrin_grant`, `vitrin_view` (observe/capture), `vitrin_actuator_pointer`, `vitrin_actuator_text`, `vitrin_consent` (events only); shim-facing `vitrin_shim_session`, `vitrin_shim_surface` (attach buffer fd, damage, commit, frame-done), `vitrin_shim_seat` (input delivery, origin-tagged per B2) | D1 (IDL dialect); D2 (handle semantics); error taxonomy: protocol error = connection death vs. request error = event | — | XML validates against a schema; every message documented in `docs/protocol/`; message count ≤ ~30 (budget discipline) |
| P1.1.2 | Build `vitrin-scanner`: XML → Rust enums/structs + encode/decode, and → C header with marshal helpers | Generated code **checked in**, regenerated via `xtask codegen` + CI diff check (shim build stays free of the Rust toolchain); no fd arrays in v0 (one fd per message max) | P1.1.1 | `cargo xtask codegen` is idempotent; round-trip property test: encode(decode(bytes)) == bytes on fuzzed valid messages |
| P1.1.3 | Handshake & versioning: hello → credential → principal bound; version negotiation | Version = single integer for v0; downgrade = refuse; credential format per D5 | P1.1.1 | Documented state machine; nothing a client sends is processed before a successful handshake — pre-`hello` traffic and traffic pipelined behind a failed `hello` drop the connection with a logged reason (requests pipelined behind a `hello` that succeeds are queued, then served after `bound`) |
| P1.1.4 | Capture/observe message design: `view.capture_frame()` → `frame_ready(fd, format, width, height, stride, flags)` | D6 (poll model, raw XRGB8888 over memfd; dmabuf handoff later is the same message with a format flag) | P1.1.1 | Spec page written; the Python SDK can express it without threads |

### E2 — Transport layer `vitrin-ipc` (P1.2)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.2.1 | Unix-socket listener + connection type: length-prefixed framing, SCM_RIGHTS send/recv, SO_PEERCRED captured at accept | Socket path convention `$XDG_RUNTIME_DIR/vitrin-0/core.sock` + per-shim private sockets; max message size; CLOEXEC hygiene everywhere | P1.1.2 | Unit tests pass fds across a socketpair; peercred recorded; fd-leak test (open-fd count flat over 10k messages) |
| P1.2.2 | Event-loop integration: Smithay's calloop on the core side; blocking sync client on the SDK side | One crate, `server`/`client` features; no async runtime in the core | P1.2.1 | The core accepts N connections inside its compositor loop without a dedicated IPC thread |
| P1.2.3 | Backpressure & misbehavior policy: slow readers, oversized messages, fd-bombs | Kill the connection, never block the compositor loop (Wayland's posture); per-connection send-queue cap | P1.2.2 | A client that stops reading gets disconnected; core frame timing measurably unaffected |

### E3 — Core compositor skeleton (P1.3)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.3.1 | `vitrind` skeleton: Smithay compositor, winit backend (nested: core is a Wayland client of the host, one host window), internal test pattern | Smithay version pin; GLES2 renderer + **pixman software fallback** (CI has no GPU) | — | `vitrind --nested` shows the test pattern at 60 Hz on GNOME and Hyprland |
| P1.3.2 | Headless mode: virtual output, fixed size (`--headless --size 1280x800`), framebuffer retained for capture | One virtual output = one realm view in MVP; timer- or damage-driven refresh | P1.3.1 | Runs on a GPU-less CI runner; internal capture yields a correct test-pattern PNG |
| P1.3.3 | Scene composition v0: composite the realm's client surfaces into the realm view; trivial layout (single maximized surface) | Layout policy isolated in one module marked "not the core's job long-term" (PRD §5.1 invariant); no decorations | P1.3.1 | A test client's shm buffer appears in the nested window and in headless capture |
| P1.3.4 | Shim-facing protocol server: accept shim connections over the inherited socketpair; implement `vitrin_shim_surface` (attach shm/memfd buffer, damage, commit, frame callbacks) | Buffer path v0 = shm/memfd copy-in (D3); frame-callback relay so the app throttles to true cadence (PRD Doc 2 §4.4) | P1.2.2, P1.1.2, P1.3.3 | A mock shim (Rust test binary) drives an animated surface; no tearing; frame callbacks pace it |
| P1.3.5 | dmabuf import path: `attach` with a dmabuf fd, imported into the GLES renderer | Format allowlist XRGB8888/ARGB8888, **linear modifier only in v0**; import failure → event telling the shim to fall back to shm | P1.3.4 | On a real GPU, shim→core frames are zero-copy (instrumented: no pixel memcpy core-side); CI stays green via shm |
| P1.3.6 | Capture service: render-to-texture of the realm view → fresh memfd handed to the requesting agent connection | Capture is always a copy (agents never see the live buffer); per-grant capture rate limit | P1.3.2, P1.1.4 | `capture_frame` matches the nested window's content (golden test, per-pixel tolerance) |
| P1.3.7 | Input intake: nested-mode host keyboard/pointer events are **the human principal**; headless has no human device | Human principal is implicit/built-in in MVP (no login); origin tag (B2) applied at intake; preemption hook point defined even with a single agent | P1.3.1 | Human can click/type into the shimmed app through the nested window (once E6 lands) |

### E4 — Capability kernel & grant store v0 (P1.4)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.4.1 | Identity: pluggable `Verifier` trait + `StaticVerifier` — principal registry in `principals.toml` (identity string + pre-shared token), checked at handshake alongside SO_PEERCRED | D5 (SPIFFE-shaped ID + token file); trait signature must already fit SVID/OIDC verifiers (PRD Doc 2 §5.1, D-008) | P1.2.1, P1.1.3 | Wrong/missing token → refused with logged reason; a handle minted on connection A presented on connection B is rejected (sender-constraint test) |
| P1.4.2 | Grant table v0: in-memory table with the PRD Doc 2 §5.2 row shape; fields unused by MVP present-but-null (`provenance_ref`, `parent_grant_id`) | No persistence in MVP (grants die with the process; restore tokens are Phase 2); `persistence` supports only `once`/`while_running` | P1.4.1 | Unit tests: expiry, verb checks, revocation effective on the very next request |
| P1.4.3 | Grant request flow: `request_grant(realm, resource, verbs, constraints)` → pending → consent (E7) → active handle | MVP resource granularity = whole realm (`realm:realm-0`), one app anyway; per-surface scoping documented as the Phase-2 refinement | P1.4.2 | State machine tested: pending → approved/denied/timeout; denial is a clean protocol event, not a hang |
| P1.4.4 | Enforcement chokepoint: every `capture_frame` and every actuation passes one function checking connection → principal → grant → verbs → constraints | `max_event_rate` via token bucket in the input router; expiry checked on use plus a proactive revocation timer | P1.4.3, P1.3.6 | Rate ceiling drops excess events with an error event; expired grant's next call fails; exactly one code path to the check (grep-provable) |
| P1.4.5 | Flight-recorder log v0: JSON-lines log of handshakes, grant lifecycle, consent decisions, actuations — with observation digests and epoch-ready fields (B1) | Explicitly **not** the signed P6 journal; one file per run; no replay tooling | P1.4.4 | A demo run's log lets a human reconstruct the session; every capture entry carries a frame digest |

### E5 — Realm & spawn manager (P1.5)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.5.1 | Realm object v0: single `realm-0` created at startup from `realm.toml` (app command, env) | Multi-realm is out, but realm IDs are in the protocol from day one so Phase 3 doesn't re-plumb | P1.3.3 | The realm is addressable in the protocol; agent grant requests name it |
| P1.5.2 | Shim spawn: core forks/execs the shim, passing (a) a socketpair fd for the core connection — realm identity assigned at fork, never claimed (PRD Doc 2 §4.1) — and (b) a private runtime dir; the shim execs the app with `WAYLAND_DISPLAY` naming only the shim's socket | Env hygiene: scrub `DISPLAY`/host `WAYLAND_DISPLAY`; leave the session D-Bus for MVP (Firefox wants it — a known hole, closed by P13 in Phase 2, documented loudly); D9: namespaces/seccomp deferred to Phase 2 | P1.3.4 | `pstree` shows core→shim→app; the app's env names only its shim; killing the shim removes the surface and the core survives |
| P1.5.3 | Lifecycle: shim crash detection (socketpair EOF + SIGCHLD), app-exit propagation, clean shutdown ordering | No restart policy in MVP (crash = surface gone, logged); zombie reaping | P1.5.2 | `kill -9` the shim mid-frame: core logs it, scene updates, no fd leaks; the agent's next capture gets "realm has no surface", not a stale frame |

### E6 — Wayland shim, C + wlroots (P1.6)

The single riskiest epic (R2, R4); starts as soon as the shim-facing protocol freezes.

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.6.1 | Shim skeleton: wlroots headless-backend compositor serving one private socket; globals: `wl_compositor`, `wl_shm`, `xdg_shell`, `wl_seat`, `wl_output`, `xdg-decoration` (no SSD), `linux-dmabuf-v1` (gated) | D11 (wlroots pinned + vendored as a Meson subproject); `wlr_scene` for simplicity; **cage** (kiosk compositor) as structural prior art | P1.1.2 (C header) | `wayland-info` against the shim lists the expected globals; `weston-terminal` runs against it (blind — no upstream yet) |
| P1.6.2 | Upstream link: shim connects to the core over the inherited socketpair; forwards the app's committed buffer + damage; relays core frame-done as `wl_surface.frame` callbacks | Buffer forwarding v0: copy into memfd → fd upstream. v1: if the app committed a dmabuf, **pass the same fd through untouched** (the shim never needs the pixels) | P1.6.1, P1.3.4 | weston-terminal's window appears in the core's nested window; damage-only updates verified in logs |
| P1.6.3 | Virtual-seat replay: shim receives origin-tagged `vitrin_shim_seat` events (pointer motion → surface-local, button, text) and replays them via its own `wl_seat` | D7 (text injection: dynamic per-codepoint keymap, the wtype technique — Firefox lacks reliable `text-input-v3`); core sends realm-view coordinates, shim maps to surface-local (D10) | P1.6.1, P1.3.4 | `input-echo` receives exactly the scripted synthetic events; "héllo→世界" arrives intact in a GTK text field |
| P1.6.4 | Firefox bring-up | `MOZ_ENABLE_WAYLAND=1`, `GDK_BACKEND=wayland`, software WebRender fallback documented; maintain a "globals Firefox touched" log to drive the stub list empirically; pin a Firefox ESR for the demo | P1.6.2 | Firefox renders and repaints in the nested window; injected pointer scroll works; injected text lands in the URL bar |

### E7 — Consent surface (P1.7)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.7.1 | Consent renderer: core-internal overlay composited above the realm view — requesting principal, realm, verbs, expiry; buttons Allow-once / Allow-while-running / Deny | D4: TCB rendering stack = tiny-skia + a small text stack (fontdue/cosmic-text) into a buffer the core composites — no toolkit in the TCB; only the two MVP ladder rungs shown (durable rungs absent, not hidden — PRD P2 honesty) | P1.3.3 | Prompt appears over the scene in nested and headless capture; visual golden test |
| P1.7.2 | Consent input routing: while a prompt is up, all human input routes exclusively to it (input grab); agent actuations are held/refused | Headless has no human → `--consent=auto-approve` policy flag for CI/demo, guarded per R6; nested-mode host input is trusted as human (documented limitation; real physical-origin verification is Phase 3) | P1.7.1, P1.3.7, P1.4.3 | Allow activates the grant; Deny returns a denial event; an actuation sent mid-prompt never reaches the app |
| P1.7.3 | Revocation UX v0: hold-Esc (core-level key hook, outside the shim's focus) revokes the agent principal's grants — the P10 dead-man switch reduced to MVP | Chord + duration configurable | P1.4.4, P1.3.7 | Holding Esc 1 s mid-demo: the agent's next actuation and capture both fail with `revoked`; the flight recorder shows it |

### E8 — Agent SDK (Python) + demo (P1.8)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.8.1 | Pure-Python wire client: framing, `socket.recvmsg` SCM_RIGHTS, handshake, sync request/reply | D8 (pure Python, no C extension; Python ≥3.11); API mirrors PRD Doc 2 §18: `connect`, `request_grant`, `grant.observe()`, `grant.actuate_*` | P1.1.2 | SDK talks to a mocked server built from protocol test vectors; fd receipt works |
| P1.8.2 | Capture ergonomics: `observe()` → object with `.raw`, `.to_png()`, dimensions | Pillow optional (raw path dependency-free) | P1.8.1, P1.3.6 | Saved PNG matches the headless test-pattern golden |
| P1.8.3 | Actuation API: `actuate.pointer.move/click(x, y)`, `actuate.text.type(str)`; grant errors as typed exceptions (`GrantExpired`, `Revoked`, `RateLimited`) | Coordinates = realm-view pixels (D10; node addressing is Phase 2) | P1.8.1, P1.4.4 | Error paths tested against a live core |
| P1.8.4 | Demo agent `examples/agent-demo/run_demo.py`: connect → grant → (consent) → capture → locate a UI feature by pixels → click URL bar → type URL → Enter → capture → assert the page changed | Deterministic target: a local static page served by the demo script (no network flake); the demo doubles as the M1.5 integration test | P1.8.2, P1.8.3, P1.6.4, P1.7.2 | `cargo xtask demo` runs it nested end-to-end; `--headless` variant runs in CI |

### E9 — Testing, CI & release hygiene (P1.9)

| ID | Task | Key decisions | Depends on | Acceptance criteria |
|---|---|---|---|---|
| P1.9.1 | CI: Rust build+clippy+test, Meson shim build, codegen-diff check, integration job (`vitrind --headless` + Python SDK tests) | GitHub Actions Linux, **no GPU assumed** (pixman + shm therefore mandatory — already forced by D3); container image with pinned wlroots deps | P1.1.2 | Green pipeline on every PR; integration job < 10 min |
| P1.9.2 | Golden-frame harness: per-pixel tolerance + SSIM fallback; goldens regenerated via `xtask bless` | Consent-UI goldens rendered with a bundled font (AA determinism) | P1.3.6 | A deliberate one-pixel scene change fails; bless flow documented |
| P1.9.3 | Protocol fuzzing: fuzz the core's decoder with arbitrary bytes + arbitrary fd counts (the most attacker-facing core surface) | cargo-fuzz; plus a "hostile client" integration test (garbage pre-handshake, huge lengths, fd spam) | P1.2.3, P1.1.2 | 24 h fuzz clean before M1.5; hostile-client tests in CI |
| P1.9.4 | wlcs conformance (stretch): curated subset (xdg-shell, seat) against the **shim** | Advisory, not gating — full wlcs is noisy | P1.6.3 | Pass-list checked in with known-failure annotations |
| P1.9.5 | Docs: `docs/protocol/` per-interface pages, README quickstart, ARCHITECTURE.md mapping code to PRD sections, demo screencast | Spec text permissively licensed from the start (D-005) | rolling | A newcomer runs the M1.5 demo from the README alone (verified on a clean machine) — **the "clean machine" half is restated by D-047(6); see "M1.5's two open criteria" in §5** |

---

## 4. Dependency graph, build order, walking skeleton

```
P1.1.1 IDL ──► P1.1.2 scanner ──►──────────────┬───────────────┐
                   │                            │               │
                   ▼                            ▼               ▼
             P1.2.1-3 vitrin-ipc          P1.6.1 shim      P1.8.1 py SDK
                   │                        skeleton            │
     ┌─────────────┤                            │               │
     ▼             ▼                            │               │
P1.4.1 identity  P1.3.4 shim-facing srv ◄──────►│ P1.6.2        │
     │             ▲                            │  upstream     │
     ▼             │                            ▼               │
P1.4.2-3 grants  P1.3.1-3 compositor      P1.6.3 seat replay    │
     │           (nested/headless/scene)        │               │
     ▼             │                            ▼               ▼
P1.4.4 enforce ◄───┴─► P1.3.6 capture     P1.6.4 Firefox   P1.8.2-3 SDK obs/act
     │                      │                   │               │
     ▼                      └───────┬───────────┴───────┬───────┘
P1.7.1-3 consent ◄──────────────────┘                   ▼
     └──────────────────────────────────────────► P1.8.4 demo ──► P1.9.* gates
```

**Two parallel tracks after the IDL freezes** — Track A (Rust: ipc → core → capkernel → consent) and Track B (C: shim skeleton → upstream → seat → Firefox). The IDL freeze (P1.1.1/P1.1.2) is the only hard serialization point. The plan is also valid fully serialized (M1.1 → M1.5) for a single maintainer (R8).

**Walking skeleton (first end-to-end target):** core (headless, pixman) renders a test pattern → Python agent connects with a static identity → grant auto-approved via `--consent=auto-approve` → agent captures the frame to PNG. No shim, no Firefox, no consent UI, no dmabuf. This exercises every seam that is *new invention* (IDL, codegen, framing, fd delivery, handshake/identity, grant table, enforcement, capture, SDK) while deferring everything that is *known-hard integration* (wlroots, Firefox, GPU).

---

## 5. Milestones within Phase 1

| Milestone | Statement of done | Contains | Named exit gate |
|---|---|---|---|
| **M1.1 — "First light"** (walking skeleton) | `vitrind` runs nested (test pattern on GNOME + Hyprland) and headless (CI); agent handshakes with static identity and captures a pixel-correct frame under an auto-approved grant | P1.1.\*, P1.2.\*, P1.3.1–2, P1.3.6, P1.4.1–3 (partial), P1.8.1–2 | (walking skeleton; no dedicated mock-free gate — see D12 below) |
| **M1.2 — "Shim runs Firefox"** | Core spawns the shim; weston-terminal, then Firefox; frames flow shim→core (shm) into the nested window; human can click/type into Firefox through it | P1.3.3–4, P1.3.7, P1.5.\*, P1.6.1–2, P1.6.4 (render half) | **#105** (P1.9.6) |
| **M1.3 — "Agent observes Firefox"** | `observe()` returns live Firefox pixels through the enforcement path; rate limits and expiry enforced; shim crash degrades gracefully | P1.3.6 wired to the realm view, P1.4.4, P1.8.2 | **#107** (P1.8.5) |
| **M1.4 — "Agent acts under grant + consent"** | Core-rendered consent (human clicks Allow in nested mode); agent injects pointer + text into Firefox; mid-prompt actuations blocked; hold-Esc revocation; sender-constraint and expiry demonstrably enforced | P1.6.3, P1.7.\*, P1.8.3 | **#108** (P1.8.6) **+ #109** (P1.7.4, hold-Esc half) **+ #138** (P1.7.5, consent half) |
| **M1.5 — "Headless + demo + hardening"** (= roadmap **M1**) | Full demo green in headless CI and impressive in nested mode; dmabuf zero-copy on at least one real GPU; fuzzing clean; docs + screencast published — **two of those four are open and are named as exceptions in "M1.5's two open criteria" below, which restates this cell rather than replacing it** | P1.3.5, P1.8.4, P1.9.\* | **#110** (P1.8.7) |

Scheduling pressure: start M1.2's shim work before M1.1 is polished — the wlroots/Firefox risk retires slowest and should soak longest.

### M1.5's two open criteria, named 2026-08-25

**REALIGNED 2026-08-25 BY D-047**, decision 6 (derived, not the owner's). The
M1.5 row above is left standing. Its named mock-free gate **#110** is closed and
D12's checklist below was run against it; what this block adds is that **two of
the four things that row's statement of done names are not evidenced by #110 and
have never been run**, so "M1.5 = roadmap M1 = done" is not read as covering
them.

- **dmabuf zero-copy on at least one real GPU** —
  [#171](https://github.com/vitrin-os/vitrin-os/issues/171), open, labelled
  `track:rust-core` / `known-limit` / `help wanted`. Its own title calls it
  *"the last unevidenced M1.5 criterion"*.
- **The 24-hour fuzz campaign** P1.9.3's acceptance criterion asks for before
  M1.5 — [#156](https://github.com/vitrin-os/vitrin-os/issues/156), open,
  labelled `track:ci-docs` / `known-limit` / `help wanted`. Its title carries the
  open question with it: *"and decide whether to schedule it"*.

**Neither carries a phase label, and this repository has no GitHub milestones by
rule** (see `CLAUDE.md`'s tracking model, which refuses them outright), so the
exception exists in this document or nowhere. Both carry `known-limit`, which is
the label that obliges every published surface to say so.

**#171 is code-blocked by [#253](https://github.com/vitrin-os/vitrin-os/issues/253),
not hardware-blocked — and the "needs a real GPU" framing hides an
implementation task inside an excuse.** The shipped shim's single upstream
attach site — `shim/src/upstream.c:412`, inside the only
`vitrin_shim_surface_req_attach_encode` call anywhere in `shim/src/` — sets

```c
.kind = VITRIN_SHIM_SURFACE_KIND_SHM,
```

as a **literal**, with no branch that could emit any other kind. P1.6.2's stated
v1 — *"if the app committed a dmabuf, **pass the same fd through untouched**"* —
was never built, so whatever of P1.3.5's core-side import path exists is
unreachable from a real app by construction. A GPU does not change that: **#253
is the work, and #171 is downstream of it.** #253 is open and carries
`track:c-shim` / `known-limit`.

**One more claim in this document is restated elsewhere rather than here.**
P1.9.5's acceptance criterion — *"A newcomer runs the M1.5 demo from the README
alone (verified on a clean machine)"* — is the same sentence D-047 decision 6
restates as M1's exit evidence, and the restatement lives in
[00-roadmap.md](00-roadmap.md) so there is one copy of it. In short, and cited
there rather than argued here: the Landlock admission floor refuses Ubuntu
22.04 (ABI 1), Debian 12 (ABI 2) and Ubuntu 24.04's GA kernel (ABI 4) — three of
the five measured distribution kernels — and Ubuntu additionally needs an
AppArmor profile that #293 records nothing installs. The packaging that would
make the original sentence true again is **filed, not scheduled**.

### D12 — Definition of done: a milestone closes only on a named mock-free integration gate

**Adopted following the #111 re-audit.** Through most of Phase 1, every
component was verified against a **mock on the far side of its seam** —
`vitrind` against `vitrin-mock-shim` (a synthetic Rust peer that animates a
hand-drawn buffer and forks no app), and the real C shim against
`shim/tests/mock_core.c` (a hand-written core stand-in). Both mocks are
useful and stay, but neither half had, at the time, ever met the *other real
half*, and the closure record for E1–E8 read "done" without either half
having run once end to end. That gap is now closed by rule:

> **A milestone M1.2–M1.5 is done only when its named integration-gate issue
> passes green, and that gate must have no mock on any seam the milestone
> claims.** `vitrin-mock-shim` and `shim/tests/mock_core.c` are
> **component/unit-test scaffolds only** — they may never be the source of a
> milestone's definition-of-done evidence. Existing green tests that use them
> stay (they still catch real regressions in the half they exercise) but are
> labelled **component tests**, never milestone acceptance, in
> [tests/integration/README.md](../../tests/integration/README.md).

The named gates (table above): **M1.2 = #105**, **M1.3 = #107**,
**M1.4 = #108 + #109 + #138**, **M1.5 = #110**. M1.1 predates this rule (walking
skeleton, no real second app existed yet to be mock-free about) and is not
retroactively gated.

**Re-audit: mock seams found, and where each one now stands.**

| Seam | Where | Status under D12 |
|---|---|---|
| `vitrind` ↔ `vitrin-mock-shim` | `tests/integration/harness.py`'s `Core()` default (`MOCK_SHIM`), used by `test_runtime_wiring.py` and `test_actuation.py` | **Component tests, not a milestone gate.** They verify startup ordering (#77) and the SDK/recorder wiring (#42) against a controllable synthetic peer — legitimate on their own terms, but neither may stand in for M1.2–M1.5 evidence. Relabelled in `tests/integration/README.md`. `test_demo.py` used to sit in this row; #110/#127 moved it off the mock default onto an explicit real shim path, and it is now the named M1.5 gate (row below). |
| real C shim ↔ `shim/tests/mock_core.c` | `shim/tests/acceptance/*.sh` (`upstream_frame_path.sh`, `seat_input_replay.sh`, `firefox_bringup.sh`) | **Shim-in-isolation smoke tests, not the milestone proof.** `firefox_bringup.sh` says so explicitly in its own header (added at P1.6.6); the equivalent statement now also appears in `shim/README.md`'s Firefox section. |
| `crates/xtask/src/main.rs` demo venues | `cargo xtask demo` and `cargo xtask demo --headless` both exec the real `vitrin-shim` (`resolve_shim_bin`), which fork/execs a real app — Firefox ESR nested, `weston-terminal`/`foot` headless | **Mock-free, as of #110 / PR #127.** The prior state is worth keeping on the record: nested execed Firefox *as if it were the shim* (structurally impossible — the core hands a shim fd 3 with an unbound `WAYLAND_DISPLAY`), and headless aliased `vitrin-mock-shim` as both the `--shim` binary and the realm's app. Neither is true now; `vitrin-mock-shim` appears in no venue, and `tests/integration/test_demo.py`'s `DemoUsesNoMockShim` grep-proves it against the two launcher files. |
| The M1.5 gate's own discriminating power | `tests/integration/test_demo.py` + `examples/agent-demo/run_demo.py` | **Was vacuous until the P1.9.8 gate-integrity pass; now real.** Being mock-free was necessary and not sufficient: the headless assertion asked for 24 changed pixels between two captures, and a real `weston-terminal`'s own asynchronous startup paint clears that unaided (measured: 569 changed pixels spanning 81 px), so the gate passed whether or not the agent's click and typed text reached the app. It now takes a settled control capture first, watches the app idle through a window at least as long as the one it later polls, and requires a change carrying the shape a typed line makes. **Read any green M1.5 run from before that change as "the demo completed against a real app", not as "the actuation landed."** The same pass fixed the real-app consent-occlusion proof in `crates/vitrin-core/src/backend/headless.rs`, which was waiting only for the view to differ from the empty-scene test pattern — satisfied by the shim's first commit, before any client attached. **The first attempt at the shape metric was itself wrong in the same family, and that is the more useful lesson:** it measured the *bounding span* of a scanline's changed pixels (last minus first) while its own prose derived a contiguous *run*, so three unrelated one-cell repaints at x=0, x=300 and x=600 — a cursor, a mode indicator, a scrollbar — cleared it with a 608 px "span" and nothing typed. A metric's name is not evidence about the metric; `ChangeProfileShapeMetrics` in `test_demo.py` now asserts that exact frame pair is rejected, in-process and binary-free. **Superseded again by the goal-directed rewrite — see the row below, which retires every threshold named in this row rather than tightening it.** |
| The M1.5 gate's app is now **repo-authored** | `shim/tests/form_target.c`, spawned by `tests/integration/test_demo.py` and `cargo xtask demo --headless` | **Mock-free, and a deliberate reduction in independence — stated rather than left to be noticed.** The goal-directed rewrite of the demo replaced the headless app: `weston-terminal` (third-party) became `form-target` (ours). It had to. The scenario is "the agent is handed a task record it did not author, fills that record into a form in a real app, submits it, and proves from pixels alone that the confirmation reflects exactly the values it was told to enter", and no third-party program offers a GPU-free, unambiguous, whole-frame response to a *specific record* that an `observe()` can assert without a human eyeballing it. **D12 holds literally:** `form-target` is a real Wayland client — it binds real globals, commits real `wl_shm` buffers, and resolves real keys through the shim's real dynamically generated keymap (D7) — and it is neither `vitrin-mock-shim` nor `shim/tests/mock_core.c`, so no mock sits on any seam M1.5 claims. **But "the app is written by the same repo that asserts on it" is a fair criticism and will be made.** The mitigations, in the same breath: (a) **precedent, not novelty** — the M1.4 actuation gate (#108) has used a repo-authored app, `click-target`, since it landed, for exactly this reason; (b) **the third-party rungs stay green and stay in CI** — `test_real_app.py` (weston-terminal), `test_real_gtk.py` (GTK), `test_real_firefox.py` (real Firefox ESR) exercise the same shim, transport and actuation chokepoint against software nobody here wrote, so a regression only `form-target` tolerates surfaces there; (c) **the pixel claim has an independent witness in the same run** — `form-target` prints a byte-exact `SUBMIT … canon=<hex>` line the gate compares against a value the *agent* computed, so an app that painted the right receipt without receiving the right bytes would have to lie consistently in two places. What this does **not** rule out: a `form-target` bug making both the bands and the `SUBMIT` line agree with a record the agent never delivered. Only a third-party app could close that, and none offers this response shape. **Two further honesty points, because both are easy to over-claim.** The receipt is a **checksum, not glyph recognition** — the agent reads back a 36-bit function of the record the app received, never the characters, so "the agent read back what it typed" is false. And there is **no language model anywhere in the demo**: the agent is deterministic, locating features by marker colour in its own capture. **On the retired thresholds:** the row above's numbers (≥ 400 changed px, a ≥ 64 px dense run, a 24 px gap tolerance, a 25 % ink ratio) were derived against `weston-terminal` glyph cells — measured 1703 changed px, 9 px contiguous run, 143 px dense run for `echo vitrin-demo`. Swapping the app invalidates that derivation, so they were **deleted, not reworded**; a reworded constant would be unjustified magic, which is the exact failure this whole subsection was fought over. What replaces them is not a diff at all but a **positive content check** — the frame carries three full-width bands whose colours are exactly what this task's checksum produces, in order, plus the assertion that a *wrong* task's bands do not match the same frame. The new constants (`MIN_FIELD_INK_PIXELS`, `MIN_BAND_ROWS`, `FIELD_RECT_INSET`, `MIN_MARKER_PIXELS`) are derived in `examples/agent-demo/run_demo.py` against `form-target`'s own geometry and re-measured on the real chain: a 12-byte value inks exactly 576 px, a 17-byte value 816 px, and the app's focus ring 2400 px. That last number is the **focus-ring trap**, the third defect of the family this subsection catalogues: a real app's focus indicator is a change *inside* the clicked field's bounding box that no typing produced, and it is *larger* than the typed text, so a naive "did anything change in the field?" check passes on it with nothing typed. `form-target` draws its ring inside the field rectangle on purpose so the gate springs the trap; the agent baselines each field **after** the click and **before** the type, insets the measured rectangle past the ring, and the gate asserts the ring's own footprint was real in that run — so the mitigation is exercised, not merely asserted about. |
| `tests/integration/test_real_app.py` / `test_real_capture_fidelity.py` / `test_real_actuation.py` / `test_real_deadman.py` / `test_real_consent.py` / `test_real_trust_band.py` / `test_real_firefox.py` / `test_real_gtk.py` | real `vitrind` → real `vitrin-shim` → real app (weston-terminal / GTK / Firefox / click-target) | **Mock-free.** These are the #105/#107/#108/#109/#138 gates, the #139 property gate, and their supporting rungs; each boots its `Core` with an explicit real shim path (`shim=str(self.shim_bin)`), grep-provably never the bare `Core()`/`self.core()` call that defaults to `vitrin-mock-shim` (see `tests/integration/README.md`). They *name* `vitrin-mock-shim`/`mock_core` only in disclaiming prose and assertion strings ("no mock in the path") — a plain-text grep for those strings is not the right proof here; check the invocation instead. **`test_real_trust_band.py` is mock-free and is not a milestone gate** — see the unspoofability subsection below; being in this row is a statement about its wiring, not about M1.4. |

Grep-proving the rule (run from repo root; both expect no output):

```bash
# (1) The MOCK-BACKED COMPONENT tests never claim to be a milestone
#     exit/acceptance gate. test_demo.py is deliberately NOT in this list any
#     more: since #110 it *is* the named M1.5 gate and says so in its own
#     docstring, which is the correct claim -- listing it here would flag its
#     own truthful prose.
rg -l 'M1\.[2-5].{0,80}(exit gate|acceptance gate)' \
  tests/integration/test_actuation.py \
  tests/integration/test_runtime_wiring.py

# (2) Every NAMED MILESTONE GATE boots Core() with an explicit real shim
#     path, never the bare Core()/self.core() call that defaults to
#     harness.MOCK_SHIM (see tests/integration/README.md for detail; a plain
#     text grep for "mock" inside these files would false-positive on their
#     own disclaiming prose, so this checks the actual invocation instead).
#     test_demo.py is named explicitly because the test_real_*.py glob does
#     not match it -- which meant this check could not see the M1.5 gate file
#     at all, the one gate whose mock-freeness the check exists to prove.
rg --files-without-match 'shim=str\(self\.shim_bin\)' \
  tests/integration/test_real_*.py \
  tests/integration/test_demo.py
```

The milestone-closing checklist (used when marking M1.2–M1.5 done in an issue
or PR) requires: (1) the named gate issue is closed; (2) its test file boots
its `Core`/shim with an explicit real binary path, never the mock defaults
(check (2) above); (3) no prose anywhere claims the milestone is met on a
component-test result; and (4) — added by the P1.9.8 gate-integrity pass —
**the gate has been watched failing.** Mock-freeness proves what a test is
*wired to*, never what it *discriminates*: both a gate that waited only for
the view to stop being the empty test pattern and one that asked for 24
changed pixels were mock-free and could not fail on the property they named.
Before citing a gate, break the behaviour it claims to prove and confirm it
goes red. Watching it go red on the *actuation* is still not enough on its
own: the replacement M1.5 predicate failed correctly when the click and the
typed text were removed, and simultaneously accepted a frame pair carrying no
typed text at all, because the quantity it measured was not the quantity its
prose named. Where a gate's criterion is a computed metric, pin the metric
itself against constructed inputs — one it must accept, and one from the
class it claims to reject.

**Closed since, against this checklist (#138):** M1.4's consent half now has
gate-level evidence — `tests/integration/test_real_consent.py` raises a real
prompt from the shipped binary over a real `click-target`, answers it from
outside the process over an inherited socketpair, and asserts the occlusion
split, the `consent_held` hold, and `issuer: human_consent` in the journal. It
was checked the way item (4) asks rather than merely written: **eleven**
separate breakages each turned it red, on a different assertion each time —
never raising the prompt; skipping `composite_over`; folding the two retained
images (pointing `view_rgba` at `latest_output_rgba`); exporting the whole
frame instead of the card's footprint (twice — once refused by the trust-band
guard, once accepted and caught by the geometry cross-check); **replacing the
occlusion window's `readback_region` with a synthetic zero buffer**; disabling
the chokepoint's `consent_held` step; suppressing its `use_decision` refusal
record; making `consent_held` refuse *captures* too (the over-broadening a
naive `assertRaises(ConsentHeld)` would have accepted); mis-issuing the
resolution; and dropping the run's `interactive+consent-injector` marker.
Removing the post-denial control click turns the gate red with a message
saying in as many words that the earlier `ConsentHeld` now proves nothing.

The synthetic-buffer breakage in that list is the one this checklist exists
for, and it was found by an adversarial reviewer *after* the gate was first
written, not before: the occlusion half was a pure ABSENCE (`green == 0`) over
bytes whose provenance nothing tested, so an export that never read the
framebuffer at all passed and printed the success line verbatim. **This is the
P1.9.8 lesson in a second dress: a metric's name is not evidence about the
metric, and neither is an absence.** The fix is a positive control — the
exported rectangle must first be shown to *be* a raster of vitrind's card
(accent ring on all four edges, exact perimeter count, opaque body, buttons,
antialiased text) at exactly the rectangle the core named — and only then is
the app's green looked for and not found. Generalisable: **where a gate's
criterion is the absence of something in a delivered artifact, the artifact's
provenance needs its own assertion, or the gate is equally satisfied by no
artifact at all.**

**Still open against this checklist:** that gate proves **occlusion**, not
**unspoofability**. It never learns the session's trusted-indicator colour —
deliberately: the secret is never written to any descriptor or file in any
build, so the instrumented core exports only the consent card's own footprint,
which is indicator-free by construction (`consent::ConsentSurface::card_rect`,
and `the_card_footprint_carries_no_indicator_pixel` which checks it).
**Adjudicated 2026-07-25: unspoofability is not an M1.4 criterion, and M1.4 is
closed on #108 + #109 + #138.** Neither the milestone table above nor this
section's verification list for M1.4 names it — M1.4 asks for core-rendered
consent, pointer+text actuation, mid-prompt actuations blocked, hold-Esc
revocation, and sender-constraint/expiry enforcement, each of which now has a
named mock-free gate. Reading an unstated criterion in at closing time would be
its own kind of dishonesty — the mirror of the understated claims this
checklist exists to catch — so the gap was tracked on its own terms as **#139**
rather than absorbed into a closed milestone. The physical click itself — the
hit test, the 500 ms guard interval, press-arms/release-commits, and the origin
check that stops an agent answering its own prompt — is likewise proven only
by `consent/grab.rs`'s own tests and that nested recipe, exactly as
`test_real_deadman.py`'s SIGUSR1 stands in for a held Escape. Both scopes are
stated in `tests/integration/README.md`'s "What the consent gate still does not
prove" and in the gate's own module docstring.

#### Unspoofability (issue #85): what is gate-proven, and what never will be

**Read this before citing "M1.4 done" for anything about the trusted
indicator.** #139 split the property in two and closed the half that can be
closed. The split is permanent, not a staging post — the second half is not
waiting on a better idea.

| Half | Claim | Status | Where the evidence is |
|---|---|---|---|
| **Negative** | A confined app's own rendering can never reach the trusted band's rows on the human-visible output, and never reaches the capture path at all. | **Gate-proven, mock-free** (property gate, **not** a milestone gate) | `tests/integration/test_real_trust_band.py` — shipped `vitrind` → real `vitrin-shim` → real `click-target`, over a real socket |
| **Positive** | A human who learned the colour off the band can tell a genuine prompt's frame from a forgery. | **Component + human evidence, permanently. Not CI-able, and closed as a CI question.** The human-in-the-loop procedure #139 also asked for is unwritten and unscheduled — see "the fourth direction" below; do not read this row as "nothing left to do". | `consent/mod.rs`'s band and frame tests; `backend/headless.rs`'s `a_prompt_reaches_human_visible_output_but_never_a_capture` and the real-app `c_shim_consent_prompt_occludes_…`; `backend/winit.rs`'s `no_presentation_path_can_drop_the_trusted_band`; `shim/docs/firefox.md` §9, run by a person |
| **The colour itself** | The indicator is a fresh per-session secret, minted from the CSPRNG before any client could connect. | **Component evidence.** No gate reaches it and none can. | `consent/indicator.rs`'s own tests; `run_session`'s startup ordering |

**Why the positive half is closed rather than open.** Any automated check that
the band is *the right colour* has to know the colour, and anything that knows
it is a channel the confined app — same uid, `/proc/<core>/fd` — can use too.
The three escapes were considered and each fails on its own terms, recorded
here so the question is not reopened by someone who has not been through it:

1. **Mirror the human-visible frame to a file.** Writes the session secret
   where a same-uid app reads it. This is what `consent/indicator.rs` forbids
   outright, and it was already rejected once, during #138.
2. **A commitment scheme** (#139's own sketch: the core publishes a hash or
   derived witness). `TrustedIndicator::generate` scales each channel into
   `[64, 255]`, so the secret has at most `192³ ≈ 7.1 M` values — 22.8 bits.
   `H(S)` over that space inverts by exhaustive search in well under a second,
   on the same machine, by the same app. Salting it makes it uncheckable by a
   harness that holds no band pixel, and publishing the salt collapses it back.
   And even a scheme immune to both is *replayable*: the human's check is
   supposed to require seeing the screen, and a witness the app can read is a
   witness the app can quote.
3. **An equality oracle** — export one boolean, "the band's rows equal the
   client's rows beneath them". No pixels, no digest, and it is the worst of
   the three: a confined app paints candidate colour `C` over its whole
   surface, reads the bit, and has `S == C`; 7.1 M commits recover the secret.
   This is the trap worth remembering, because it passes the "export no
   pixels" rule that looks like the right rule.

So the rule the #139 instrumentation holds to is stricter: **every field the
core exports must be a constant function of the run, independent of the
*value* of the indicator** — checked mechanically by `band_witness.rs`'s
`a_report_does_not_depend_on_the_bands_colour` (and again, over composites
that also carry the scrim, the card and the trusted ring, by
`…_with_a_card_up`), which requires two runs identical but for the secret to
produce byte-identical reports.

**The fourth direction, which those three do not touch: a human in the loop.**
#139 proposed it first — "a nested-mode gate with a human in the loop,
extending `shim/docs/firefox.md` §9 into something recorded and repeatable
(accepts that it is not CI-automatable)" — and the reasoning above is no
argument against it, because it is the one direction where nothing a program
can read ever learns the colour: the channel is an eye. It is **not done**, and
saying "closed" without saying that would be the understatement this checklist
exists to catch. What is there today is one clause of §9 ("visible in the
trusted indicator band, issue #85") in a recipe about the dead-man chord;
there is no written procedure in which a person notes the band's colour at
startup, is shown a confined app's rasterized counterfeit of a consent card,
and records that it is unframed or wrong-framed. Writing that — and a fixture
app that renders the counterfeit, which does not exist either — is real,
unscheduled work, tracked nowhere as of this edit. It would not make the
positive half CI-able and would not change the "Not CI-able" verdict in the
table above; it would move that row's evidence from an incidental mention to a
signed-off procedure, which is a different and smaller claim than a gate.
Recorded here so that "closed" reads as *adjudicated* rather than *unmentioned*.

**What the negative gate proves, precisely** — restated on 2026-08-25, because
[#304](https://github.com/vitrin-os/vitrin-os/issues/304) made the old
statement describe a world the tree no longer has. A real `click-target`,
clicked by the agent through the real chokepoint, repaints its **whole
surface** from black to red; that is the strongest counterfeit available to
something that cannot observe the colour it would have to match. **Until #304
"its whole surface" included the band's rows** — the app was configured at the
output's size and the band overdrew it — and the gate's capture claim was that
those rows carried exactly the app's own colour. Since #304 the app is
configured at `ViewGeometry::usable()` and — so long as it commits the size it
was told — cannot address those rows at all, so the claim is the stronger one
that replaced it: the rows the core reserves
are ONE colour in **both** capture artifacts (the agent's `observe()` frame and
`--capture-dump`), the same colour in both, **byte-identical before and after
the repaint**, none of the colours the app paints, and carrying a channel below
the indicator's `[64, 255]` floor — so "the band is not in this capture" is
certainty rather than a 1-in-7-million coincidence, by the same floor argument
as before over a different constant.

Meanwhile the core-side witness reports `band_changes == 0` across every
composite **it evaluated**. Per this checklist's own generalisation — an
absence needs the artifact's provenance asserted, or it is equally satisfied by
no artifact at all — that zero is held up by counterweights in the same reply:
`probe_changes` increases across the repaint, so the witness does see change
when there is change; `composites` rises by **at least two** across a span
containing exactly one `band` request, which is the load-bearing form of that
assertion because `answer_band` recomposites before it reports, so each read
bumps the counter by one on its own and a bare "it went up" would be satisfied
by a witness wired only into the reply path; `tracks_view` refuses a frozen or
erased human-visible framebuffer (which would hold its band rows constant for
free); `band_uniform` refuses a partly-overdrawn or blended band; `refusals ==
0`; and `probe_fnv`, a digest of *realm-view* rows just below the band, must
equal the digest the harness computes over its own dump of the same instant.

**One counterweight stopped weighing, and #304 added the two that replace it.**
`band_changes == 0` used to mean *"the app's repaint did not reach these
rows"*. The app cannot reach them now, so nothing it does can raise that
counter and the zero is the inset's doing rather than the band's;
`band_uniform` goes the same way, because an unpainted matte is one opaque
colour. Measured rather than argued: with `composite_trust_band` made an
unconditional `return` in the shipped binary, the gate's first reading came
back `band_changes=3, band_uniform=1, tracks_view=1, view_reserved=1,
refusals=0, band_over_matte=0` — every older band criterion passing, and the
`3` traceable to the core's own background and consent scrim showing through an
absent band rather than to the client. So the reply carries two more fields and
the gate asserts both: `view_reserved` (the realm view's reserved rows are the
core's own matte, so an app committing the size it was told has no way to
address them) and `band_over_matte` (a band was drawn over that matte).
**`band_over_matte` is now the only criterion in this gate that a session with
no trusted band on the screen fails.**

**One bound on `view_reserved`, stated here because a plan document that
overclaims is how the next reader inherits it.** `Scene::compose` clips a
surface against the *whole* view rather than the usable rectangle, so an app
that ignores its `configure` and commits a buffer more than
`2 * reserved_top()` rows taller is centre-cropped back into the reserved rows
and the band overdraws it there as it always did. `view_reserved` reads the
composite it is handed and goes false in that case, which is honest and is not
a core regression; `band_witness.rs`'s
`a_client_that_ignores_its_configure_can_still_reach_the_reserved_rows` drives
it against the real compositor and asserts `band_over_matte` still holds. So
the property is structural for a cooperating client and the overdraw it always
was for an overflowing one — and issue #85's claim is unchanged either way,
because the band is composited last over whatever reached those rows.

The gap between "every composite it evaluated" and "every composite of the
session" is closed by code, not by the gate: `BandWitness::observe` is called
from `HeadlessOutput::present`, the headless backend's single composition path.
Say it that way round when citing this — the gate rules out a witness that only
looks when asked, which is the mistake worth guarding mechanically; it does not
count the session's composites independently and cannot.

**What it does not prove, stated so a later reader cannot over-read it.** It
proves a negative. It says nothing about whether the band is the right colour,
nothing about the per-prompt trusted ring, nothing about the nested backend
(it is the headless CPU composite; `backend/winit.rs` holds the two nested
presentation paths against each other at component level), and nothing a human
would call "unforgeable". **A green run here is not evidence that the trusted
indicator cannot be forged.**

Watched failing, as item (4) requires: four breakages of the real binary each
turned it red on a different assertion — `composite_trust_band` made a no-op
(`band_changes` 1 ≠ 0); the human-visible frame composited into the capture's
retained image as well (5120 of 5120 band-row pixels off-colour, in one
colour); `BandWitness::observe` stubbed out (the witness reports nothing and
the run refuses to believe its zero); and `probe_fnv` computed over a synthetic
buffer (the digest cross-check fails). The metric itself is additionally pinned
in-process and binary-free in `band_witness.rs`, against one frame pair it must
accept and one — the no-op band's — it must reject.

The instrumentation is as narrowly gated as #138's injector, and rides the same
channel rather than opening a second: the `vitrin-core/consent-injector` cargo
feature (never a deployment build), `--headless`, and
`--consent-injector-fd N` naming an inherited socketpair. The witness type is
compiled under `cfg(any(test, feature = "consent-injector"))` so its arithmetic
stays unit-tested in a plain `cargo test`; its wiring — the field on
`HeadlessOutput`, the call in that backend's composite, the `band` reply — is
under the feature alone. A shipping `vitrind` computes nothing and answers
nothing, and the request is a *read* that confers nothing, so it adds no
authority to the channel it rides.

A third scope belongs in that list and is now recorded in both places: the
gate says nothing about the human-visible frame **outside** the card
footprint. With `click-target` that is structural rather than an omission an
extra assertion could close — the export is clamped to the card, the card is
blitted opaque last, and the realm view outside the card is (measured) 93 840
px of a single black, so a regression erasing the realm view from the
human-visible output entirely leaves the exported window byte-identical.
`backend/headless.rs`'s `a_prompt_reaches_human_visible_output_but_never_a_capture`
and `backend/winit.rs`'s `the_nested_window_uploads_the_consent_overlay` are
what catch that, at component level; both were confirmed red against it.

That review found a gap one level up, now closed too: `unittest discover`
collects whatever `test_*.py` files happen to exist, so a **missing** named
gate was indistinguishable from a green suite — not a gate that cannot fail,
but a gate that cannot be noticed. `tests/integration/run.sh` and CI's "Guard
against milestone-gate drift" step now assert every named gate module is
present, and that the two build-feature lists agree, before anything else runs.
`run.sh` keeps **two** lists for this, `MILESTONE_GATES` and `PROPERTY_GATES`,
and the split is not bookkeeping: a milestone gate's absence is a claim about
that milestone's definition of done, and `test_real_trust_band.py` (#139) is
deliberately not one — it is guarded exactly as hard and cited for its own
property only.

### Verification per milestone

- **M1.1:** codec round-trip property tests; grant-table state machine with injected clock; headless golden (exact — synthetic pattern); sender-constraint two-connection test; hostile-client tests.
- **M1.2:** `input-echo` verifies the shim's Wayland environment before Firefox; mock-shim frame-flow test (deterministic animated buffer, assert frame sequence + damage); Firefox smoke (local page rendering a known solid color, assert dominant color); manual nested matrix on GNOME + Hyprland.
- **M1.3:** agent-captured frame vs. core-internal capture agree (SSIM — proves the grant path adds no distortion); rate-limit test (100 captures/s against a 5/s grant); chaos test (`kill -9` the shim during a capture loop).
- **M1.4:** scripted consent via a test-only privileged input injector (clearly test-gated); assert mid-prompt actuations never reach `input-echo`; Unicode pangram fidelity into GTK entry and Firefox URL bar; revocation latency ≤ one round-trip.
- **M1.5:** the demo script is the acceptance test; instrumented zero-memcpy proof for dmabuf on real hardware; 24 h decoder fuzz; 1 h soak (flat fd count and memory); wlcs subset advisory; fresh-machine README walkthrough. **The dmabuf proof and the 24 h fuzz are open (#171, #156) and the fresh-machine walkthrough's premise is restated by D-047(6) — see "M1.5's two open criteria" above.**

---

## 6. Phase-1 decision register (local decisions; project-wide ones live in [20-decision-log.md](20-decision-log.md))

| # | Decision | Recommendation | Deadline |
|---|---|---|---|
| D1 | Protocol IDL | Wayland-XML dialect with our own scanner (`vitrin-scanner`) — wayland-scanner can't express grant-bearing handles or the credential handshake. Generated code checked in. | Before any other code |
| D2 | Handle semantics | Wayland-style per-connection client-allocated object IDs; server validates every ID against the connection's grants at the single chokepoint. No global IDs on the wire. | With D1 |
| D3 | Buffer path order & formats | shm/memfd first, dmabuf second (M1.5). v0: XRGB8888/ARGB8888, linear modifier only; explicit dmabuf→shm fallback event. Keeps CI GPU-free and M1.2 unblocked. | Before P1.3.4 / P1.6.2 |
| D4 | Consent rendering in a compositor that owns the screen | Core-internal overlay composited above the realm view, drawn with tiny-skia + fontdue — no toolkit in the TCB, no second host window; exclusive input grab while visible. Headless: `--consent=` policy flag, loudly logged. | Before P1.7.1 |
| D5 | Static identity format | SPIFFE-shaped ID (`vitrin://local/agent/demo`) + pre-shared random token in a file; core checks `principals.toml` and records SO_PEERCRED. Behind the `Verifier` trait (D-008). | Before P1.4.1 |
| D6 | Capture model | Poll (request/response), one frame per request, raw pixels over a fresh memfd, always a copy. Streaming deferred. | With P1.1.4 |
| D7 | Text injection | Shim-side virtual keyboard with dynamically generated keymap (wtype technique) — works with Firefox today; `text-input-v3` is the Phase-2 IME workstream (E2.8). `actuate.text` semantics = "deliver this Unicode string", never "press these keys". | Before P1.6.3 |
| D8 | SDK strategy | Python-only for Phase 1, pure-Python wire client; the Rust `vitrin-sdk` is the second implementation keeping the protocol honest. TypeScript deferred. | Before P1.8.1 |
| D9 | Shim sandboxing depth | Environment-structural only in MVP (private socket, scrubbed env, own runtime dir); namespaces/seccomp/Landlock arrive with the Phase-2 powerbox (E2.6/E2.7). Documented as a known temporary gap — the MVP's security claims stay honest. | Before P1.5.2 |
| D10 | Actuation coordinate space | Realm-view pixel coordinates (what the agent observed is what it addresses); the shim maps view→surface-local. Semantic addressing is Phase 2. | With P1.1.1 |
| D11 | wlroots consumption | Pin one release, vendor as a Meson subproject (API churns every cycle); budget an upgrade task per phase. | Before P1.6.1 |
| D12 | Milestone definition-of-done | A milestone (M1.2–M1.5) closes only when its named integration-gate issue (§5) passes green with no mock (`vitrin-mock-shim`, `mock_core.c`) on any seam it claims; mock-based tests are relabelled component tests, never milestone acceptance. | Adopted at #111, before closing any of M1.2–M1.5 |

---

## 7. Phase-1 risks

- **R1 — Smithay nested-mode maturity.** The winit backend is primarily a dev harness (niri/COSMIC run on DRM). Risks: input-model gaps, HiDPI oddities, host-compositor quirks. *Mitigation:* keep nested rendering trivial (one window, one texture blit + overlay); test on GNOME and Hyprland from M1.1; headless is the fallback demo venue and CI never depends on nested.
- **R2 — wlroots as a library.** API churns per release, docs thin, and "tiny compositor serving exactly one app, forwarding upstream" is an unusual shape (closest prior art: gamescope, cage). *Mitigation:* pin + vendor (D11); crib structure from cage; keep the global list a contract, not a floor. *Reserve option:* a Smithay-based Rust shim is viable but weakens the PRD §17 reuse rationale — a deliberate documented pivot, not drift.
- **R3 — dmabuf across the shim boundary.** Format/modifier mismatches, multi-GPU, implicit-sync stalls. *Mitigation:* D3 (shm first; dmabuf is an M1.5 optimization with automatic fallback); linear-only allowlist; per-GPU compatibility notes. MVP success does not depend on zero-copy (PRD caveat: performance numbers are design targets).
- **R4 — Firefox quirks.** Binds many globals, behaves differently without them, Wayland path evolves per release. *Mitigation:* bring-up ladder weston-terminal → GTK app → Firefox (M1.2 gates on the terminal); pin an ESR; drive the stub list from the shim's "globals touched" log; software WebRender fallback.
- **R5 — Text/keymap fidelity.** Synthesized keymaps are known-fiddly (keymap size, xkb state, apps that read the keymap once). *Mitigation:* `input-echo` fidelity tests before Firefox; restrict demo text to what the technique handles; the clean fix is E2.8.
- **R6 — Consent-in-headless contradiction.** A careless `auto-approve` default would quietly rot the security story. *Mitigation:* auto-approve only behind an explicit flag that prints a persistent warning and refuses to run if the identity registry contains more than the demo principal.
- **R7 — TCB dependency creep.** Consent text rendering, capture encoding, config parsing all tempt heavyweight deps into `vitrin-core`. *Mitigation, as built (issue #201):* [`deny.toml`](../../deny.toml) at the repo root, enforced on every PR by the `deny` job in `.github/workflows/ci.yml` in the same blocking posture as `codegen-diff`. An advisory fails only the PR that brings it; `main` is checked once a day by `.github/workflows/dependency-audit.yml`, which keeps an issue of what it finds (issue #422). It carries the dependency count as a number so "reviewed each milestone" has something to compare against, an itemised `[bans] multiple-versions` decision rather than a blanket allow, an advisory ignore-list where every entry names its reachability argument and its exit condition, and `[bans] deny` tripwires for the crate classes this project has refused in prose (image decoders; text-shaping and vector-rasterization stacks). *Mitigation as originally stated, and what became of it:* the same sentence promised "a checked-in cargo-deny budget for `vitrin-core`, reviewed each milestone" from Phase 1 onward, and no such file existed until issue #201 — so no milestone review can have applied it, and this row said otherwise for the whole of Phase 1. The second clause, "PNG encoding lives in the SDK, never the core", is also no longer true as written: WS-E.2.4 (issue #216) put an encoder in the core as `crates/vitrin-png`. The rule that survived is narrower and is stated where it is enforced — encode-only, in-tree, dependency-free, **no decoder** — with the image-codec crates that would break it now denied by name in `deny.toml`.
- **R8 — Single-maintainer schedule.** The two-track plan assumes parallelism that may not exist. *Mitigation:* milestone order valid fully serialized; IDL + docs-first posture keeps the project enterable by a second contributor at any point (Q8).
