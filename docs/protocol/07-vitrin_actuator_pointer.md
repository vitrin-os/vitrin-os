# vitrin_actuator_pointer — pointer actuation facet

**Interface version:** 2 · **Connection class:** principal · **Grant verb:** `actuate_pointer` · **Messages:** 5 requests + 0 events (`click_node`, `reveal_node` since 2)

> Framing, object-id rules, the fatal/recoverable taxonomy, delivery classification, and versioning are defined once in [00-conventions.md](00-conventions.md) and are not restated here. This page documents only what `vitrin_actuator_pointer` adds.

## Purpose

`vitrin_actuator_pointer` is the pointer-injection capability: it folds pointer motion, button presses, and scrolling into one facet for version 1. It is one of the three authority facets that a principal receives from a grant — the sibling of [`vitrin_view`](06-vitrin_view.md) (observation) and [`vitrin_actuator_text`](08-vitrin_actuator_text.md) (text injection). Where the view lets an agent *see* the realm, this facet lets it *point*.

The facet sits below a [`vitrin_grant`](04-vitrin_grant.md) in the object graph: it is co-minted with the grant by [`vitrin_realm.request_grant`](03-vitrin_realm.md) and never exists independently of one. It carries the interface annotation `verb="actuate_pointer"`, which means every request on it exercises that verb; the scanner uses this annotation to build the `(interface, opcode) → required-verb` table that the enforcement chokepoint consults. The facet holds no state of its own — it is a thin, typed door onto the grant's single server-side enforcement function.

The design idea is coordinate honesty. All coordinates are **realm-view pixels**: what the agent observed in a captured frame from [`vitrin_view`](06-vitrin_view.md) is exactly what it addresses here. The core (and, on the shim side, [`vitrin_shim_seat`](11-vitrin_shim_seat.md)) maps realm-view coordinates down to surface-local coordinates; the agent never reasons about surface geometry. Coordinates outside the view are clamped, not rejected, and `move`, `button` and `scroll` never detect that a target moved underneath a stale observation.

At version 1 the facet is deliberately primitive. It offers `move`, `button`, and `scroll` and nothing else; a client-level click is composed as `move` → `button` press → `button` release → [`sync`](01-vitrin_handshake.md). Intent-level requests arrive as siblings, leaving these primitives valid forever. Version 2 adds the first two, both addressed to a node of the view's [semantic tree](12-semantic-nodes.md) rather than to a pixel, under **compare-and-swap** on the epoch the agent observed: [`click_node`](#click_node-since-2), which clicks the node, and [`reveal_node`](#reveal_node-since-2), which asks the app to scroll it into view. They are the two requests on this interface that can detect a stale observation, and each answers one with [`vitrin_grant.stale`](04-vitrin_grant.md#stale) rather than acting. Intent-level motion (a drag with duration and easing, interpolated server-side) is still a later addition.

## The cursor model

PRD §5.1's P1 promises each principal "its own cursor (or cursorless)". This interface is where that lands on the wire. Decision **D-017** settles it; the summary below is normative prose restating the IDL.

**Identity: the facet is the cursor's name.** Each principal has exactly one virtual pointer per realm it holds pointer authority over, and `vitrin_actuator_pointer` is that pointer's only name on the wire. `move` moves *this principal's* pointer, never a shared one. This is why per-principal cursors need no new agent-facing vocabulary: the agent-facing half of the wire is already principal-relative, and object ids are per-connection and sender-constrained, so a principal structurally cannot address another's pointer.

**Cursorless is by construction, not by declaration.** A principal that never petitions for `actuate_pointer` has no pointer. The headless-fleet case — an agent that only observes — costs nothing and needs no wire message. There is deliberately **no request** by which a principal declares, disowns, or hides a cursor, and the absence of a *hide* request is itself a decision: a visually distinct agent cursor is a **human override** (PRD P10), so cursor visibility is never the actuating principal's own choice.

**Cursors are core-composited.** A realm may never supply the pointer bitmap: [`vitrin_shim_surface`](10-vitrin_shim_surface.md) has no cursor-surface role and will not gain one. A realm that drew its own could paint a **decoy cursor** and mislead the human about where input is going — the same spoofing class the consent surface exists to exclude. A pointer image an app paints is ordinary content inside its realm view, never the pointer the core composites.

**Who may see whose** is a relation, not a flag, and it is settled on the observation side — asymmetrically, on purpose. A captured frame contains no cursor except the human's, and that one only for a grant holding the distinct `observe_cursor` verb (meaningful only alongside `observe`, and refused `unsupported` in version 1). Seeing another *agent's* cursor is not purchasable by any verb, at any verb set, ever. See [`vitrin_view`](06-vitrin_view.md#what-a-capture-does-not-contain) for the table.

### Version-1 limitation, stated rather than implied

Version 1 delivers **one shared pointer position** per realm view to the shim: [`vitrin_shim_seat`](11-vitrin_shim_seat.md) events carry `origin`, not principal identity, so a realm's app sees a single pointer whoever moved it. **Drawing is not delivery:** the core *does* composite this principal's own cursor into human-visible output, from a position only this principal's motion moves, and that changes nothing about what the shim is delivered. Whether the **human's** cursor is composited depends on who owns the display, and the answer changes nothing about delivery: in nested operation the core composites none, because the host desktop draws it outside the realm view entirely; on bare metal (WS-E.3.2, [D-029](../plan/20-decision-log.md)), where there is no host desktop, the core draws the human's pointer itself, or the human has none. Both answers sit at the human-visible output stage, alongside the consent overlay and the trust indicator, so neither can reach a captured frame.

That shared position is why the core needs a defensive rule in its consent grab: emulated motion must not relocate the position the human's hit test reads, or an agent holding a pointer grant could slide the hit target under the human's finger and turn a click aimed at *Deny* into an *Allow*. **Per-principal delivery deletes that special case rather than complicating it** — the human's hit test follows the human's pointer because they are structurally distinct. It also clarifies preemption: with one pointer, "physical input preempts agent input" is a contention rule; with N+1 pointers there is nothing to contend for on the pointer axis, and preemption is purely about focus and actuation ordering.

Per-principal delivery is **deferred to M2** (spec 1.0-candidate) and arrives as `since`-gated sibling events on `vitrin_shim_seat` that also name the principal. Nothing on *this* interface changes when it does.

## Lifecycle

Instances of `vitrin_actuator_pointer` come into existence in exactly one way: as one of the five `new_id` arguments of [`vitrin_realm.request_grant`](03-vitrin_realm.md). There is no factory request on this interface and no other path to one. The `new_id` obeys the multi-`new_id` rule (distinct, strictly increasing in argument order, above the connection watermark; see [00-conventions.md](00-conventions.md)).

The facet is **born inert**. From petition time it confers nothing: it exists as a live object id, but every request on it is checked at *use* time against the grant's effective verb set at the single enforcement chokepoint. Until the grant emits [`resolved(granted, …)`](04-vitrin_grant.md) with `actuate_pointer` in its effective verb set, every request here is refused recoverably with [`vitrin_grant.refused(actuate_pointer, not_granted, …)`](04-vitrin_grant.md). A grant that resolves without `actuate_pointer` (the human narrowed the verb set) leaves this facet permanently inert.

Version 1 defines **no destructor** on this interface. The facet lives for the connection; when its grant later expires or is revoked the facet goes inert again — its requests yield recoverable refusals (`expired`, `revoked`), never a fatal `invalid_object`. A release destructor is a documented growth seam on [`vitrin_grant`](04-vitrin_grant.md), not here. Because ids are never reused, a client that keeps sending after inertness is always answered recoverably.

## Requests

All five requests are **fire-and-forget**: they carry no reply and receive no per-request acknowledgement. When the chokepoint refuses one, the failure arrives asynchronously as [`vitrin_grant.refused(actuate_pointer, …)`](04-vitrin_grant.md), which MAY be coalesced per the delivery classification (at most one `refused(rate_limited)` per grant per bucket-refill window; at most one `refused` per grant per `(verb, code)` pair until a subsequent request on the grant succeeds). A client bounds refusal discovery to one round trip by following its actuations with [`vitrin_handshake.sync`](01-vitrin_handshake.md) and reading until `done`, raising on any `refused` seen.

Coordinates outside the realm view are **clamped**, not refused — clamping is a non-error, documented behavior, not a wire signal. ([`click_node`](#click_node-since-2) and [`reveal_node`](#reveal_node-since-2) carry no coordinates.)

### `move(x: int, y: int)`

| arg | type | description |
|---|---|---|
| `x` | int | realm-view x in pixels (signed; clamped into the view) |
| `y` | int | realm-view y in pixels (signed; clamped into the view) |

Moves this principal's virtual pointer to realm-view `(x, y)`. The agent-facing coordinate is an integer because agents address captured pixels; the corresponding [`vitrin_shim_seat.motion`](11-vitrin_shim_seat.md) event carries fixed-point coordinates so later server-side motion synthesis can be sub-pixel without a signature change.

**Delivery:** fire-and-forget. **Failure:** recoverable via `vitrin_grant.refused(actuate_pointer, …)`.

### `button(button: uint, state: button_state)`

| arg | type | description |
|---|---|---|
| `button` | uint | Linux evdev button code (e.g. `BTN_LEFT` = `0x110`). Not enum-bounded; any evdev code is accepted |
| `state` | uint (enum [`button_state`](#enum-button_state)) | `pressed` or `released` |

Presses or releases `button` at the current pointer position. The button code is a raw Linux evdev code and is not validated against an enum on the wire; `state` is strictly enum-typed, so an out-of-range `state` value is a fatal `invalid_argument` (see [Failure modes](#failure-modes)).

**Delivery:** fire-and-forget. **Failure:** recoverable via `vitrin_grant.refused(actuate_pointer, …)`.

### `scroll(axis: axis, value120: int)`

| arg | type | description |
|---|---|---|
| `axis` | uint (enum [`axis`](#enum-axis)) | `vertical` or `horizontal` |
| `value120` | int | high-resolution scroll amount; one wheel notch is `+120` or `-120` |

High-resolution scroll on one axis. The `value120` unit follows the Wayland high-resolution scroll convention: one physical wheel notch equals `±120`, so fractional and continuous scroll are expressible without a distinct discrete-scroll message.

**Delivery:** fire-and-forget. **Failure:** recoverable via `vitrin_grant.refused(actuate_pointer, …)`.

### click_node (since 2)

```
click_node(node_id: uint, expected_epoch: uint)
```

| arg | type | description |
|---|---|---|
| `node_id` | uint | core-owned id of the node to click, as [`observe_tree`](06-vitrin_view.md#observe_tree-since-2) serves it; nonzero |
| `expected_epoch` | uint | the tree version at which the agent observed the node |

Clicks the primary button (`BTN_LEFT`, press then release) on node `node_id` of the semantic tree of this grant's realm view, under compare-and-swap on `expected_epoch`. Request opcode 3, appended after `scroll`.

- **`node_id`** is a core-owned node id, as `observe_tree` serves it ([12 — semantic nodes](12-semantic-nodes.md)): nonzero, never reissued within the view. `0` names no node a core ever serves, so a correct client never sends it: fatal `invalid_argument`.
- **`expected_epoch`** is the tree version at which the agent observed the node: a [`tree_ready.version`](06-vitrin_view.md#tree_ready-since-2) this view served.

**The comparison.** The click is performed **if and only if** the view's tree holds the node now **and** the node's epoch is at most `expected_epoch` **and** the node is not in transition. Otherwise nothing is delivered and the click is answered by [`vitrin_grant.stale`](04-vitrin_grant.md#stale). A node's epoch is the view epoch at which it last changed in a way that makes an act aimed at it stale — its bounds, its role, its disabled or hidden state, the text of a text target (its `value` and [its runs](12-semantic-nodes.md#a-text-over-4096-bytes)), its removal or reparenting, or what names it — and never earlier than the view's last geometry or stacking change, which moves every node at once (PRD Doc 2 §7; D-018(5)). Any other change, to it or to another node, leaves the node's epoch where it was.

**What names a node** is its own name, its ancestors' names and headings, and the text of the row, list item or dialog it is in. An app may draw another row into the same toolkit objects, as a virtual list does while it scrolls: the button's own record is as it was, and it is now another row's button. A click aimed at the row the agent observed is answered `stale`. The application's, windows' and documents' own names do not count, nor the value of a text target or of a range such as a progress bar. Plain text beside a button, in a container that is none of these, does not count either, so an agent that relies on it must read it again before it acts ([limits](../book/src/limits.md)).

**A node in transition** (P2.3.4) — its states carry [`node_state`](12-semantic-nodes.md) `in_transition`, set by the shim while it sees the node move and the app draw — is answered `stale` whatever its epoch, even at the very version that marks it: its bounds are a reading of a move, and a click at their centre would land where the node was. The core **refuses rather than waits**: holding the click until the node settles would hold it inside the core, on the compositor loop, for as long as the app animates. The `stale` names, in `retry_after_epoch`, the epoch at which the core expects the node to settle ([`vitrin_grant.stale`](04-vitrin_grant.md#stale)); entering or leaving transition moves no node's epoch, so an observation made while the node moved is good again once it settles where it was observed.

An `expected_epoch` **above** the view's current epoch names an epoch the view never had, which a correct client could not hold: fatal `invalid_argument`. That is decided only after the chokepoint has judged the grant, exactly as [`observe_tree`](06-vitrin_view.md#observe_tree-since-2) decides a `since_version` ahead of the view.

**Where the click lands.** This principal's pointer is moved to the **centre of the node's rectangle in the view** — its `bounds` placed by the surface's position in the view, clipped to the surface and then to the view: the rectangle a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix) covers for it — and the button is pressed and released there. The motion, the press and the release are delivered as **one admitted use**, so no other use of this grant falls between them. A node whose rectangle is empty there (no bounds, or bounds wholly outside the surface or the view) has no point to click, and is answered `stale` too, though its epoch did not move: the core never clicks somewhere the node is not. [`reveal_node`](#reveal_node-since-2) is how an agent brings such a node into view first.

The pointer **stays where the click put it**, so a later `move`, `button` or `scroll` on this facet starts from there.

**Order: authority first, then staleness.**

- The grant is judged before the node is compared. A click through a grant that is not granted, expired or revoked is refused that, and **never** answered `stale`: a holder whose authority is gone learns nothing of whether the node changed.
- Under a `node:` grant the target must be in the granted subtree **now**. A target outside it, or no longer in the tree, is refused `not_granted`, never `stale`: an id the grant does not reach is not compared.
- `no_surface` is judged before the comparison.
- The comparison comes before `consent_held`, `preempted` and the rate bucket, so a stale click spends no token and is not held back for a prompt or a hand it would still be stale after. It counts against the connection's [refused-use ceiling](04-vitrin_grant.md#the-refused-use-ceiling) instead.

**Delivery:** fire-and-forget; an admitted click produces no wire acknowledgement. **Failure:** every refusal is the actuation set on `vitrin_grant.refused(actuate_pointer, …)`, coalescible as for the primitives above. A click not performed because its target is not as observed is answered by `vitrin_grant.stale(actuate_pointer, node_id, …)` instead, which is **not** a refusal and is **never coalesced**: every one is answered, in request order, so a `sync` after a batch of clicks bounds the discovery of every one.

### reveal_node (since 2)

```
reveal_node(node_id: uint, expected_epoch: uint)
```

| arg | type | description |
|---|---|---|
| `node_id` | uint | core-owned id of the node to bring into view, as [`observe_tree`](06-vitrin_view.md#observe_tree-since-2) serves it; nonzero |
| `expected_epoch` | uint | the tree version at which the agent observed the node |

Asks the app to scroll node `node_id` of the semantic tree of this grant's realm view into view, under compare-and-swap on `expected_epoch`. Request opcode 4, appended after `click_node`.

A tree holds nodes that are not on screen, and [`click_node`](#click_node-since-2) answers `stale` for one, because the core never clicks where a node is not. This request brings such a node there first. It is a request **of its own**, never a hidden step of `click_node`: scrolling changes what the person at the screen sees, so it is judged, refused and recorded under its own name.

**`node_id`, `expected_epoch` and the comparison mean what they mean on [`click_node`](#click_node-since-2).** The app is asked if and only if the view's tree holds the node now, the node's epoch is at most `expected_epoch`, and the node is not in transition. Otherwise nothing is delivered and the request is answered by [`vitrin_grant.stale`](04-vitrin_grant.md#stale). A `node_id` of `0`, and an `expected_epoch` above the view's current epoch, are fatal `invalid_argument` on the same terms.

**The one difference:** a node with no point in the view is what this request is for, so it is **never** answered `stale` for having none. A node that is already in view is a legal target too.

**What is delivered.** One [`vitrin_shim_seat.reveal_node`](11-vitrin_shim_seat.md#reveal_node) event, which names the source node to the shim that described it, by the [`source_key`](12-semantic-nodes.md#the-source-key) the shim gave its record. The shim asks the app's own accessibility support to scroll. The core moves no pointer, presses nothing and moves no focus: this principal's pointer stays where it was. A node whose record carries no `source_key`, or one that another record of the tree carries too, cannot be named to the shim: the request is admitted and nothing is delivered.

**An admitted `reveal_node` proves nothing.** Not every toolkit can scroll to a node, and one that cannot may still say that it did, so the core reports no outcome, not even the toolkit's own answer. What shows that the node came into view is its `bounds` in a **later tree**. A scroll moves the node, and so its epoch: the agent observes again, finds the node's bounds inside the view, and clicks at **that** version, since a click at the version it observed before the scroll is `stale`. When the bounds do not arrive, the agent can still turn the wheel ([`scroll`](#scrollaxis-axis-value120-int)), which is judged and recorded as what it is.

**Only a node of the tree can be revealed.** A row that a virtualized list has not made has no node, and so no id to name here.

**Order, and every refusal, are `click_node`'s:** authority first, then staleness; under a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix) a target outside the granted subtree, or no longer in the tree, is refused `not_granted` and never compared. What the app scrolls to show a node is usually a container around it, so under a `node:` grant content outside the granted subtree can move with it. That widens nothing the grant covers, which is still the subtree's rectangles, read at each use.

**Delivery:** fire-and-forget; an admitted `reveal_node` produces no wire acknowledgement. **Failure:** as [`click_node`](#click_node-since-2)'s — refusals on `vitrin_grant.refused(actuate_pointer, …)`, coalescible; `vitrin_grant.stale(actuate_pointer, node_id, …)`, **never** coalesced.

### Failure modes

**Fatal** (connection dies via [`vitrin_handshake.error`](01-vitrin_handshake.md); the client violated something it could have known):

- An out-of-range value for the strictly-typed enum arguments (`button.state`, `scroll.axis`) is fatal `invalid_argument`.
- *(since 2)* A `click_node` or `reveal_node` whose `node_id` is `0`, or whose `expected_epoch` is above the view's current epoch, is fatal `invalid_argument` — the second decided only after the chokepoint has judged the grant, so a holder the chain refuses gets that refusal instead.
- Generic grammar and object-graph violations (unknown opcode, malformed frame, unexpected fd, an id at or below the watermark) are the connection-global fatal codes defined in [00-conventions.md](00-conventions.md). No fatal code is specific to this interface.

**Recoverable** (the facet lives; a well-formed request whose authority or target changed underneath it) — every failure of a *well-formed* pointer request surfaces as [`vitrin_grant.refused(verb = actuate_pointer, code, retry_after_ms)`](04-vitrin_grant.md). The applicable `refusal` codes are:

- `not_granted` — the grant is not (or not yet) active, was denied, or `actuate_pointer` is outside its effective verb set (the inert-facet case); or, under a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix), the use is outside the node's subtree: a `move` to a point outside it, a `button` or `scroll` before this grant's first admitted `move` or while that move's point is no longer inside it. Nothing is delivered. An admitted `button` or `scroll` under a `node:` grant lands at that last admitted `move`, which the core re-asserts first. A `click_node` or `reveal_node` under a `node:` grant whose target is outside the subtree, or no longer in the tree, is refused `not_granted` and never compared.
- `expired` — the grant's expiry passed.
- `revoked` — the grant was revoked (hold-Esc, panel, or policy); effective on the very next request.
- `rate_limited` — the grant's `max_event_rate` token bucket is empty; `retry_after_ms` hints the refill.
- `preempted` — physical human input owns the target right now. *(What "the target" is with several realms is the server's to decide and the IDL does not fix it; see [`vitrin_grant`](04-vitrin_grant.md#refusal) for what the reference core answers.)*
- `consent_held` — a prompt of this principal's own is up, its pending petition's or its own [file picker](13-vitrin_powerbox.md#while-an-ask-is-pending)'s; agent actuation is refused, never delivered to the app.
- `no_surface` — the realm has no surface (its shim crashed or exited).
- `internal` — a server-side failure during this use.

**Not a refusal: `stale`** *(since 2)*. A `click_node` or `reveal_node` the grant authorized but the core did not perform, because its target is not as an act at `expected_epoch` requires, is answered by [`vitrin_grant.stale`](04-vitrin_grant.md#stale) — a separate event, not a [`refusal`](04-vitrin_grant.md#refusal) code, so the list above and the enum are unchanged. A use is answered by at most one of the two, and authority is judged first.

## Enums

Both enums are **defined on this interface** and are **shared** cross-interface: [`vitrin_shim_seat.button`](11-vitrin_shim_seat.md) references `vitrin_actuator_pointer.button_state`, and [`vitrin_shim_seat.scroll`](11-vitrin_shim_seat.md) references `vitrin_actuator_pointer.axis`. This keeps the agent actuation path and the human/replay path on one vocabulary.

### enum `button_state`

| entry | value | meaning |
|---|---|---|
| `released` | 0 | button released |
| `pressed` | 1 | button pressed |

### enum `axis`

| entry | value | meaning |
|---|---|---|
| `vertical` | 0 | vertical scroll |
| `horizontal` | 1 | horizontal scroll |

Neither enum is a bitfield.

## Flows

Message sequences below use the direction key **A→C** (agent→core) and **C→A** (core→agent). They are the scenarios from the canonical flow set that exercise this facet, corrected for the final XML shapes: the three facets are co-minted by `request_grant` (there is no `grant.bind` step), the petition terminal is [`vitrin_grant.resolved`](04-vitrin_grant.md), and use-time failures arrive on [`vitrin_grant.refused`](04-vitrin_grant.md).

### Flow 1 — click the URL bar (M1.4 demo, pointer segment)

Prerequisite: a grant has resolved `granted` with `actuate_pointer` in its effective verb set, co-minting `pointer` (this facet). A click is `move` + press + release + `sync`.

1. A→C `vitrin_actuator_pointer.move(x_urlbar, y_urlbar)` — realm-view pixels located from a prior capture.
2. A→C `vitrin_actuator_pointer.button(BTN_LEFT, pressed)`
3. A→C `vitrin_actuator_pointer.button(BTN_LEFT, released)`
4. A→C `vitrin_handshake.sync(cookie)`
5. C→A `vitrin_handshake.done(cookie)` — no `refused` arrived ahead of it, so all three actuations were delivered.

(Server-side, each accepted request is relayed to the app's shim as an origin-tagged [`vitrin_shim_seat`](11-vitrin_shim_seat.md) event with `origin = emulated`.)

### Flow 2 — revocation mid-loop (hold-Esc)

Prerequisite: an active grant; the human holds Esc and the core revokes it.

1. A→C `vitrin_actuator_pointer.move(x, y)` — the next actuation after revocation.
2. C→A `vitrin_grant.refused(actuate_pointer, revoked, 0)` — the actuation never reached the shim; the SDK raises `Revoked`. With a following `sync` this is observable within one round trip.

### Flow 3 — expiry

Prerequisite: a grant issued with a short expiry that has now elapsed.

1. A→C `vitrin_actuator_pointer.move(x, y)`
2. C→A `vitrin_grant.refused(actuate_pointer, expired, 0)` — the SDK raises `GrantExpired`. The same code appears on the [`vitrin_actuator_text.type`](08-vitrin_actuator_text.md) and [`vitrin_view.capture_frame`](06-vitrin_view.md) paths: one chokepoint, one voice.

### Flow 4 — rate-limit flood (actuation twin)

Prerequisite: an active grant with a low `max_event_rate`; the agent floods pointer requests.

1. A→C `vitrin_actuator_pointer.move(…)` ×N at a rate above the bucket.
2. C→A `vitrin_grant.refused(actuate_pointer, rate_limited, retry_after_ms)` — **coalesced**: because these are fire-and-forget requests, at most one `refused(rate_limited)` is emitted per grant per bucket-refill window (contrast [`vitrin_view.capture_frame`](06-vitrin_view.md), whose refusals are reply-bearing and never coalesced). This prevents an error storm from colliding with backpressure death.

### Flow 5 — click a node under compare-and-swap (since 2)

Not one of the canonical scenarios above, which predate version 2. Prerequisite: an active grant with `observe` and `actuate_pointer`; the agent has observed the tree and found the button it wants as node `17` at version `41`.

1. `[the app moves the button and commits; the view's epoch, and node 17's, are now 43]`
2. A→C `vitrin_actuator_pointer.click_node(17, 41)`
3. A→C `vitrin_handshake.sync(cookie)`
4. C→A `vitrin_grant.stale(actuate_pointer, 17, 43, 0)` — nothing was delivered, and the connection lives. `retry_after_epoch` is `0`, because the button is not in transition: observe again, then decide. Had the observed tree at `43` marked the button `in_transition`, the answer would have named an epoch above `43` instead, and the agent would observe again once the view had reached it.
5. C→A `vitrin_handshake.done(cookie)`
6. A→C `vitrin_view.observe_tree(41, 0)` → C→A `vitrin_view.tree_ready(…, 43, …)` — the button is still node `17`, at its new bounds.
7. A→C `vitrin_actuator_pointer.click_node(17, 43)`; A→C `vitrin_handshake.sync(cookie2)` → C→A `vitrin_handshake.done(cookie2)` — no `stale` and no `refused` ahead of it, so the click was delivered at the centre of the button's new rectangle.

### Flow 6 — click a node that is not on screen (since 2)

Prerequisite: as flow 5; the agent has found the button it wants as node `90` at version `12`, with bounds below the bottom of the view.

1. A→C `vitrin_actuator_pointer.reveal_node(90, 12)`; A→C `vitrin_handshake.sync(cookie)` → C→A `vitrin_handshake.done(cookie)` — no `stale` and no `refused` ahead of it, so the request was admitted. It says nothing of what the app did with it.
2. `[the shim asks the app to scroll; the app draws the page at its new offset, and the shim pushes the tree that goes with it]`
3. A→C `vitrin_view.observe_tree(12, 0)` → C→A `vitrin_view.tree_ready(…, 15, …)` — node `90`'s bounds are inside the view, so it came into view. Were they not, the agent would observe again for as long as it is willing to wait, and then turn the wheel with `scroll`.
4. A→C `vitrin_actuator_pointer.click_node(90, 15)` — at the version that showed the bounds. At `12` it would be answered `stale`: the scroll moved the node.

## Growth

Named version-2+ seams, each purely additive (a new message or enum entry, never a changed signature — see the additive-safety appendix in [00-conventions.md](00-conventions.md)):

- **Intent-level motion.** A `drag(x0, y0, x1, y1, duration_ms, easing)` family arrives as `since="2"` sibling requests on this interface, interpolated server-side. The version-1 `move`/`button`/`scroll` primitives remain valid forever; intent motion is layered above them, not a replacement.
- **Epoch-guarded siblings — landed at version 2 (P2.3.2).** [`click_node`](#click_node-since-2), at request opcode 3, paired with the `since="2"` event [`vitrin_grant.stale`](04-vitrin_grant.md#stale) at that interface's event opcode 2, and with [`vitrin_actuator_text.type_into`](08-vitrin_actuator_text.md#type_into-since-2) on the text facet. An actuation can now assert "act only if this node is still as I observed it at epoch E", which the version-1 wire cannot express. The primitives are unchanged: `move`, `button` and `scroll` still clamp and still never detect a stale observation. No verb bit was needed — `click_node` exercises `actuate_pointer` through this interface's `@verb` like every other request here. `stale`'s `retry_after_epoch` was reserved for nodes in transition, and P2.3.4 filled it: nonzero exactly for a node in transition.
- **Bringing a node into view — landed at version 2 (P2.3.9).** [`reveal_node`](#reveal_node-since-2), at request opcode 4, delivered as [`vitrin_shim_seat.reveal_node`](11-vitrin_shim_seat.md#reveal_node) at that interface's event opcode 10. It is judged as `click_node` is and answered by the same `stale`; no verb bit was needed ([D-054](../plan/20-decision-log.md)).
- **Key actuation is a different verb.** Chord and raw-key injection are not added to this pointer facet; they arrive as a distinct `actuate_key` verb (a later entry in the [`vitrin_grant.verb`](04-vitrin_grant.md) bitfield) with its own facet. The pointer facet stays pointer-only.
- **Per-principal pointer delivery.** The shared-position limitation above is corrected on the *shim* side: `since`-gated sibling events on [`vitrin_shim_seat`](11-vitrin_shim_seat.md) that name the principal, each still ending with `origin` so the schema's B2 rule holds. This interface is unchanged by that correction — `move` has always meant "this principal's pointer" — which is exactly why the wire does not need to change shape when it lands (D-017, deferred to M2).
