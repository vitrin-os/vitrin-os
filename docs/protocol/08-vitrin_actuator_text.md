# vitrin_actuator_text — the text-injection facet

**Interface version:** 2 · **Connection class:** principal · **Grant verb:** `actuate_text` · **Messages:** 2 requests + 0 events (`type_into` since 2)

## Purpose

`vitrin_actuator_text` is the capability facet through which a principal delivers Unicode text to a granted realm target. Its single semantic is *"deliver this Unicode string"* — never *"press these keys."* The payload bypasses keymaps and input methods entirely; the delivery path (a dynamically generated keymap synthesized by the shim) is an implementation detail the agent cannot observe or address. An agent that wants a page to receive the characters `héllo世界` sends exactly those characters, and the [shim seat](11-vitrin_shim_seat.md) replays them against the app — no charset negotiation, no keycode arithmetic, no double-shift hazard.

In the object graph this interface is one of the three authority facets co-minted by [`vitrin_realm.request_grant`](03-vitrin_realm.md), alongside [`vitrin_view`](06-vitrin_view.md) (observation) and [`vitrin_actuator_pointer`](07-vitrin_actuator_pointer.md) (pointer actuation). All three hang off a single [`vitrin_grant`](04-vitrin_grant.md) capability handle, and all use of them is checked at one server-side enforcement chokepoint whose refusals are delivered on that grant. The facet carries no authority of its own: it is a typed name that the chokepoint validates against the grant's effective verb set at the moment of each request.

The design idea is a clean separation between *intent* and *mechanism*. Agents speak in the vocabulary they can verify — Unicode text they observed in a captured frame or composed themselves — while the mechanism of turning that text into input events the app understands lives entirely below the wire, inside the trusted shim. This keeps xkb, keymaps, and input methods out of the agent's trusted surface, and it keeps the wire message stable across every layout the app might use.

Key chords (Ctrl+C, Alt+Tab, and the like) are deliberately **not** expressible by agents in version 1. Chord actuation is a distinct verb — key actuation — reserved for a later phase; see [Growth](#growth). Version 1 draws the line at "deliver text," and the one control-character escape below is the only structured input the facet admits.

Version 2 adds [`type_into`](#type_into-since-2), a sibling of `type` addressed to a node of the view's [semantic tree](12-semantic-nodes.md) under **compare-and-swap** on the epoch the agent observed. It delivers text exactly as `type` does, and only to a node that still is as the agent observed it and holds focus; otherwise it delivers nothing and is answered by [`vitrin_grant.stale`](04-vitrin_grant.md#stale). `type` is unchanged and stays valid forever.

## Lifecycle

An instance of `vitrin_actuator_text` comes into existence only as the `text` argument of [`request_grant`](03-vitrin_realm.md#request_grant): that one request atomically mints the grant handle, its consent observer, and the three facets (view, pointer, text) as distinct `new_id`s obeying the [multi-`new_id` rule](00-conventions.md#32-multi-new_id-rule). There is no getter and no other constructor — a principal cannot obtain a text facet except by petitioning.

The facet is **born inert**. It confers nothing until its grant resolves `granted` *and* the effective verb set carries the `actuate_text` bit (see [`vitrin_grant.verb`](04-vitrin_grant.md#verb)). While the grant is pending, and forever after if the grant resolves `denied`, `timed_out`, `unavailable`, `unsupported`, or `busy`, every request on this facet refuses recoverably with [`not_granted`](04-vitrin_grant.md#refusal). The same holds if the grant later goes dead (expiry or revocation) or if `actuate_text` was requested but the human granted a narrower verb set: inert facets refuse, they never fault.

Version 1 defines **no destructor** on this interface. The facet is not independently released; it dies when its grant dies, which in v1 happens when the grant expires, is revoked, or the connection closes (all v1 grants die with the connection — there is no grant persistence). Per the [inert-ID rule](00-conventions.md#33-no-destructors-inert-objects-tolerate-dead-events), object ids are never reused, so any late request the agent sends to a dead facet is safely answered with a recoverable refusal rather than a fatal `invalid_object`.

## Requests

### type

```
type(text: string)
```

| arg | type | description |
| --- | --- | --- |
| `text` | string | UTF-8 text to deliver, at most 4096 bytes (byte length of the encoded string, not codepoint count). |

Delivers the UTF-8 `text` to the granted target. The string is injected as characters, not as key events; the shim's dynamic keymap is responsible for making each character appear in the focused app.

**Control-character rule (normative).** Exactly two C0 control characters are legal in the payload, and each has a fixed rendering the delivery path MUST honor:

- a newline `U+000A` MUST be rendered as a **Return** keypress, and
- a tab `U+0009` MUST be rendered as a **Tab** keypress.

This is the mechanism by which an agent submits a form or presses Enter after typing a URL: the Enter travels as a trailing `\n` in the same `type` payload (see [Flow 1](#flow-1--type-a-url-and-press-enter)). **Every other control character is fatal** — the rest of C0 (`U+0000`–`U+001F`), DEL (`U+007F`), and C1 (`U+0080`–`U+009F`), i.e. the whole Unicode `Cc` category. A correct client never emits them; a payload containing any such control character is a client bug, resolved as the fatal error `invalid_argument`.

<a id="under-a-node-grant"></a>
**Under a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix) a text may not move focus and go on (normative).** Focus is judged once, for the whole string. So a text is refused `not_granted`, and none of it is delivered, if it holds

- a tab anywhere: Tab leaves the element, or
- a newline anywhere but as its last character: Return may leave the element, and what followed would land wherever focus went.

An agent that has several lines to type sends one request per line, and each is judged against the focus the app last stated at that moment.

A newline that **ends** the text is delivered. **Return acts on the focused element and may submit the form around it**, which is wider than the node. That is accepted rather than refused: pressing Enter in a field is an ordinary use of the field, and nothing in the tree tells the core what a given app's Return does. A `node:` grant with `actuate_text` over a field is therefore authority to submit what that field submits. A whole-realm grant's text is not restricted by any of this.

**Failure modes.**

- *Fatal* (`invalid_argument`, carried on [`vitrin_handshake.error`](01-vitrin_handshake.md#error), then the connection closes): the payload exceeds 4096 bytes, is not well-formed UTF-8, contains a NUL, or contains a disallowed control character. These are grammar violations the client could have known about — see the [error razor](00-conventions.md#5-error-taxonomy).
- *Recoverable* refusals arrive as [`vitrin_grant.refused`](04-vitrin_grant.md#refused)`(verb = actuate_text, code, retry_after_ms)`. The applicable [`refusal`](04-vitrin_grant.md#refusal) codes are the full **actuation** set — eight of the enum's nine: `not_granted` (grant pending, denied, dead, or `actuate_text` outside the effective verb set; or, under a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix), the view's tree does not have exactly one focused node inside the granted subtree, or the text [could move focus and go on](#under-a-node-grant), and nothing is delivered), `expired`, `revoked`, `rate_limited` (with `retry_after_ms > 0`), `preempted` (physical human input owns the target — what "the target" is with several realms is the server's to decide, see [`vitrin_grant`](04-vitrin_grant.md#refusal)), `consent_held` (a prompt of this principal's own is up, its pending petition's or its own file picker's; agent actuation is refused, never delivered to the app), `no_surface` (the realm's shim crashed or exited), and `internal`. The ninth, `capacity`, is launch-only (version 2) and can never refuse a `type`; see [`vitrin_launcher`](16-vitrin_launcher.md).

**Delivery class: fire-and-forget.** `type` bears no reply. A well-formed, authorized `type` produces no wire acknowledgement; its effect is observed by capturing a later frame. Because it is fire-and-forget, its refusals MAY be coalesced per the [delivery classification](00-conventions.md#6-delivery-classification): at most one `refused` per grant per `(verb, code)` until a subsequent request on that grant succeeds, and at most one `refused(rate_limited)` per grant per bucket-refill window. An agent that needs to bound error discovery to one round trip issues a [`sync`](01-vitrin_handshake.md#sync) barrier after its actuations and waits for `done`.

### type_into (since 2)

```
type_into(node_id: uint, text: string, expected_epoch: uint)
```

| arg | type | description |
| --- | --- | --- |
| `node_id` | uint | core-owned id of the node to type into, as [`observe_tree`](06-vitrin_view.md#observe_tree-since-2) serves it; nonzero |
| `text` | string | UTF-8 text to deliver, at most 4096 bytes — `type`'s bound |
| `expected_epoch` | uint | the tree version at which the agent observed the node |

Delivers `text`, exactly as [`type`](#type) does, to node `node_id` of the semantic tree of this grant's realm view, under compare-and-swap on `expected_epoch`. Request opcode 1, appended after `type`.

**The text rules are `type`'s, unchanged:** at most 4096 bytes of UTF-8, newline rendered as Return and tab as Tab, and every other Unicode `Cc` control character fatal `invalid_argument`. Under a `node:` grant, [the same texts](#under-a-node-grant) are refused `not_granted`.

**`node_id`, `expected_epoch` and the comparison mean what they mean on [`vitrin_actuator_pointer.click_node`](07-vitrin_actuator_pointer.md#click_node-since-2).** The text is delivered **if and only if** the view's tree holds the node now **and** the node's epoch is at most `expected_epoch` **and** the node is not in transition (P2.3.4); otherwise nothing is delivered and the use is answered by [`vitrin_grant.stale`](04-vitrin_grant.md#stale). A `node_id` of `0`, and an `expected_epoch` above the view's current epoch, are fatal `invalid_argument` on the same terms — the second decided only after the chokepoint has judged the grant.

**The target must hold focus.** This request does **not** move focus. The text is delivered only while the node is the tree's **one focused node** — [`node_state`](12-semantic-nodes.md) `focused` on it and on no other node. A node that is not, though its epoch did not move, is answered `stale` too: focus is not in the invalidating list, so an agent that observed the node focused and finds it no longer is told so here, rather than having its text land wherever focus went. An agent focuses a node first with `click_node`, which needs `actuate_pointer`.

Why it does not focus: a text grant that could focus a node would be a pointer grant by another name, and `actuate_text` is separately attenuable from `actuate_pointer` for exactly that reason.

**Order, and every refusal other than `stale`, are `click_node`'s:** authority first, then staleness; under a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix) a target outside the granted subtree, or no longer in the tree, is refused `not_granted` and never compared; `no_surface` before the comparison; the comparison before `consent_held`, `preempted` and the rate bucket.

**Delivery class: fire-and-forget.** An admitted `type_into` produces no wire acknowledgement. Its refusals coalesce as `type`'s do; its `stale` answers are **never coalesced** — every one is answered, in request order, so a [`sync`](01-vitrin_handshake.md#sync) after the batch bounds the discovery of every one.

## Enums

This interface defines no enums of its own, and neither request carries an enum argument. The facet answers in one shared enum defined elsewhere:

- **`vitrin_grant.verb`** — the grantable-verb bitfield. This facet corresponds to the `actuate_text` bit (value `4`). See [`vitrin_grant.verb`](04-vitrin_grant.md#verb). Refusals on this facet, and `stale` answers to `type_into`, always carry `verb = actuate_text`.

The `refusal` codes cited under [`type`](#type) are likewise defined on [`vitrin_grant`](04-vitrin_grant.md#refusal), not here.

## Flows

Message sequences below use the direction key from the [conventions page](00-conventions.md): `A→C` agent→core, `C→A` core→agent, `C→S` core→shim, `[ ]` out-of-band.

### Flow 1 — type a URL and press Enter

Excerpt of the M1.4 demo (scenario **b**), from the point the grant is active and the URL bar has been clicked. `request_grant` has already co-minted the `view`, `pointer`, and `text` facets; the grant resolved `granted` with `observe | actuate_pointer | actuate_text`.

1. `A→C` `view.capture_frame()` → `C→A` `view.frame_ready(...)` — SDK locates the URL bar by pixels.
2. `A→C` `pointer.move(x_urlbar, y_urlbar)`; `A→C` `pointer.button(BTN_LEFT, pressed)`; `A→C` `pointer.button(BTN_LEFT, released)` — realm-view pixel coordinates; the shim maps and replays them (see [pointer flows](07-vitrin_actuator_pointer.md#flows)).
3. `[Firefox focuses the URL bar and repaints]`
4. `A→C` **`text.type("http://127.0.0.1:8000/\n")`** — the Enter travels as the trailing `\n` in the same payload.
5. `C→S` `shim_seat.text("http://127.0.0.1:8000/\n", origin = emulated)` — the shim replays via its dynamic keymap; the `\n` becomes a Return keysym.
6. `A→C` `handshake.sync(cookie)` → `C→A` `handshake.done(cookie)` — flush any pending refusal before asserting.
7. `A→C` `view.capture_frame()` → `C→A` `view.frame_ready(...)` — SDK asserts the page changed versus the frame from step 1.

There is no wire event between steps 4 and 6 in the success case: `type` is fire-and-forget, and the barrier in step 6 is what proves no refusal was queued.

### Flow 2 — actuation after expiry

From scenario **e**: a grant issued with a 5-second expiry; the clock advances and the grant is marked expired (by a proactive timer or by the check at use time).

1. `A→C` `text.type("late")`
2. `C→A` `vitrin_grant.refused(verb = actuate_text, code = expired, retry_after_ms = 0)` — the text never reaches the shim; the SDK raises `GrantExpired`.

The same shape applies to revocation (scenario **d**, `code = revoked`), rate-limiting (`code = rate_limited`, `retry_after_ms > 0`), a held consent prompt (`code = consent_held`), and shim death (`code = no_surface`): one chokepoint, one refusal voice, the `verb` field always naming `actuate_text`.

### Flow 3 — type into a node under compare-and-swap (since 2)

New at version 2, not from the canonical scenarios. Prerequisite: an active grant with `observe`, `actuate_pointer` and `actuate_text`; the agent has observed the tree and found a search field as node `23`, at version `57`, not focused.

1. `A→C` `pointer.click_node(23, 57)` — focuses the field; `type_into` cannot ([why](#type_into-since-2)).
2. `A→C` `handshake.sync(cookie)` → `C→A` `handshake.done(cookie)` — no `stale` and no `refused` ahead of it, so the click was delivered.
3. `A→C` `view.observe_tree(57, 0)` → `C→A` `view.tree_ready(…, 60, …)` — the app has pushed a tree with node `23` the one focused node. Focus moving did not move node `23`'s epoch, so `57` would still pass the comparison; it is the tree's focus that `type_into` needs, and the tree only says so once the app has pushed it.
4. `A→C` **`text.type_into(23, "vitrin\n", 60)`**
5. `C→S` `shim_seat.text("vitrin\n", origin = emulated)`
6. `A→C` `handshake.sync(cookie2)` → `C→A` `handshake.done(cookie2)` — nothing ahead of it, so the text was delivered.

Had the field lost focus between steps 3 and 4, step 4 would have been answered `C→A` `vitrin_grant.stale(actuate_text, 23, …, 0)` and no character would have reached the shim.

## Growth

Every seam below is purely additive: version-1 signatures are immutable, and each addition is a new message or a new appended enum entry, never a change to `type`.

- **Node-addressed text — landed at version 2 (P2.3.2).** [`type_into`](#type_into-since-2), at request opcode 1, answered by [`vitrin_grant.stale`](04-vitrin_grant.md#stale) when its target is not as observed. A sibling, not a changed `type`: `type` keeps its version-1 meaning (deliver to wherever focus is, no staleness detection). No verb bit was needed — `type_into` exercises `actuate_text` through this interface's `@verb`.

- **Key actuation (a distinct verb).** Chords and raw key input are out of scope for `actuate_text` by design. A later phase introduces a separate key-actuation verb; it appends a new bit to [`vitrin_grant.verb`](04-vitrin_grant.md#verb) (the version-1 bits `observe`/`actuate_pointer`/`actuate_text` are untouched) and adds its own facet. Text delivery and key actuation stay orthogonal capabilities, so `type` never has to grow a "modifier" argument.
- **Further text primitives** (a value-bearing "set this field's value", should one arrive) would be appended as sibling requests gated by `since`, exactly as `type_into` was and as the [pointer facet](07-vitrin_actuator_pointer.md#growth) reserves room for intent-level motion. The version-1 `type` primitive stays valid forever.

None of these changes the wire shape of `type` or the inert-until-granted lifecycle described above.
