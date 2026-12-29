# vitrin_shim_surface — the shim-to-core buffer path

**Interface version:** 2 · **Connection class:** shim · **Messages:** 8 requests + 3 events (`push_tree`, `set_tree_source`, `mark_described`, `push_rows`, `decline_rows` and `request_rows` since 2)

> Framing, object-id rules, the error taxonomy, delivery classification, and versioning are defined once in [00-conventions.md](./00-conventions.md) and are not restated here. This page documents only what `vitrin_shim_surface` adds.

## Purpose

`vitrin_shim_surface` is the channel through which a per-app shim forwards its app's rendered buffers up to the core for composition into the realm view. It is a [shim-connection](./00-conventions.md#12-the-two-connection-classes-and-their-bootstrap-objects) interface: it is spoken only over a core-inherited socketpair, never on the principal listening socket, and its opcodes are unreachable from a principal connection (an attempt is a fatal protocol error with no special casing).

The interface transplants Wayland's proven pending-state model. `attach` and `damage` mutate a *pending* state that has no visible effect; `commit` atomically latches that pending state into the surface's *current* state. This split is what makes a frame update a single indivisible fact on the wire — the core never composites a half-updated surface — and it lets the shim relay its app's own `wl_surface` semantics upward without translation.

Buffers are named by shim-chosen integer cookies (`buffer_id`) rather than by protocol objects. This is deliberate: a buffer is a transient, high-churn thing, and minting a wire object per buffer would burn ids on every frame. The cookie is opaque to the core; the core only echoes it back in `buffer_done` to hand ownership of that buffer back to the shim. Because the whole path is one-fd-per-message ([a framing invariant](./00-conventions.md#24-the-one-fd-per-message-invariant)), a single `attach` carries exactly one buffer fd, and the core can always drain and close a dropped frame's fd without consulting the schema.

An instance is created by [`vitrin_shim_session.create_surface`](./09-vitrin_shim_session.md). Nothing in version 1 hard-codes exactly one surface per shim, though the version-1 core composites realm surfaces with a trivial single-maximized layout.

## Lifecycle

A `vitrin_shim_surface` is minted by `vitrin_shim_session.create_surface`, which allocates its `new_id` on the shim connection. There is no destructor in version 1 — the surface lives for the connection ([version 1 defines no destructors](./00-conventions.md#33-no-destructors-inert-objects-tolerate-dead-events)).

The surface is destroyed only when the shim connection dies. Socketpair EOF is shim death: the core survives, closes every buffer fd it still holds for the connection (no fd leaks), and drops the realm's surface from the scene. Agents observing that realm get [`vitrin_grant.refused(observe, no_surface)`](./04-vitrin_grant.md) on their next capture — never a stale frame. Version 1 has no shim restart policy.

Because this is a shim connection, there is no fatal-error event: a shim protocol violation is a *log-and-close* condition (the shim is a core-spawned disposable child, and the core log is the debugging channel). See [Failure modes](#failure-modes-on-this-interface) below for the named conditions this interface can trigger.

## Requests

All three requests are **fire-and-forget** ([delivery classification](./00-conventions.md#6-delivery-classification)): none carries a reply, and none is individually acknowledged. Their effect becomes observable through the buffer-lifecycle events (`buffer_done`, `frame_done`) and, ultimately, through what the core composites. There is no sync barrier on shim connections.

### attach

```
attach(buffer_id: uint, fd: fd, kind: uint, format: uint, width: uint, height: uint, stride: uint)
```

| arg | type | description |
|---|---|---|
| `buffer_id` | uint | shim-chosen cookie identifying this buffer; echoed by the matching `buffer_done` |
| `fd` | fd | the buffer's file descriptor: a memfd (`kind` shm) or a dmabuf (`kind` dmabuf) |
| `kind` | uint (enum [`kind`](#kind)) | what the fd is |
| `format` | uint (enum [`vitrin_view.format`](./06-vitrin_view.md#format)) | pixel format as a DRM fourcc value |
| `width` | uint | buffer width in pixels |
| `height` | uint | buffer height in pixels |
| `stride` | uint | row stride in bytes |

Stages a buffer as the surface's pending buffer for the next `commit`. `buffer_id` is the shim's own cookie for this buffer; it need not be unique across time except that it must not name a buffer whose ownership has not yet returned via `buffer_done` (see `bad_order` below). The cookie is how buffer identity is carried *without* buffer objects.

`format` references the [`format` enum defined on `vitrin_view`](./06-vitrin_view.md#format) — the same DRM-fourcc namespace the agent-facing capture path uses, so the shim's supply side and the agent's observation side never diverge on pixel encoding.

In version-1 practice `kind` is `shm`: the fd is a memfd, and the core copies its pixels in at `commit`. `kind` `dmabuf` is *the same message* — a single-plane buffer with a linear modifier implied. There is deliberately no modifier argument the core could fail to honor, and no plane-count argument; multi-planar formats and explicit modifiers are a [version-2 growth seam](#growth) that arrives as a since-gated parameter builder (one fd per message), so the one-fd-per-message rule never becomes a wall.

**Failure modes.** Geometry inconsistent with the fd's actual size, a zero dimension, or a stride overflow is the log-and-close condition `invalid_buffer`. Re-attaching a `dmabuf` `buffer_id` that has not yet received its `buffer_done` is the log-and-close condition `bad_order`. Neither delivers a wire event — the connection is logged and closed. These are conditions a correct shim can always avoid; they are not recoverable refusals.

### damage

```
damage(x: int, y: int, width: int, height: int)
```

| arg | type | description |
|---|---|---|
| `x` | int | rectangle x in buffer coordinates |
| `y` | int | rectangle y in buffer coordinates |
| `width` | int | rectangle width |
| `height` | int | rectangle height |

Adds one buffer-coordinate damage rectangle to pending state. The request is repeatable: rectangles accumulate as a union until the next `commit`. Damage travels per-rectangle on the wire (never pre-coalesced to the full surface) so that damage-only updates are verifiable in the core log.

Damage is a hint — the core MAY repaint more than the damaged region. Out-of-bounds rectangles are clamped, not fatal.

It may name too much and never too little. The core takes a pixel that the damage of a `commit`'s buffer leaves out for the one the surface already had, and serves it under a `node:` grant as such ([`mark_described`](#mark_described-since-2)). An empty rectangle names no pixel, so a buffer that changed nothing is committed with one. A buffer committed with no `damage` at all is taken for changed throughout.

**Failure modes.** `damage` against a surface that has never been attached is the log-and-close condition `bad_order`. Out-of-bounds rectangles are a non-error (clamped).

### commit

```
commit()
```

Takes no arguments. Atomically latches the pending `attach` and pending `damage` into the surface's current state. This is the only point at which staged state becomes visible to the core's compositor; before `commit` the pending state has no effect.

A `commit` with no new pending `attach` re-presents the current buffer with the new damage — a repaint. This is legal, not an error.

Every `commit` is owed one [`frame_done`](#frame_done), so commits not yet answered cost the core memory it cannot reclaim on its own. A shim SHOULD wait for the `frame_done` of a surface's last `commit` before it commits that surface again; the reference shim does. The core bounds the unanswered commits of a connection (the reference core: 64).

**Failure modes.** `commit` against a surface that has never been attached is the log-and-close condition `bad_order`. The `commit` past the bound on unanswered commits is the log-and-close condition `resource_exhausted`.

Since version 2, `commit` also latches a pending [`push_tree`](#push_tree-since-2): the buffer, its damage and its semantic tree become current together, or not at all.

### push_tree (since 2)

```
push_tree(fd: fd, size: uint, version: uint, format: uint<vitrin_view.tree_format>)
```

Stages the surface's semantic tree for the next `commit` (P2.1.2). Tree state is **double-buffered surface state applied at `commit`**, beside `attach` and `damage`, so a committed tree can never describe pixels that are not on screen. A `commit` with no new `push_tree` keeps the current tree. A second `push_tree` before `commit` replaces the pending one. A **connection** has one pending tree: a `push_tree` on one surface also discards the one pending on another, whose next `commit` then keeps its current tree. So a shim sends `push_tree` right before the `commit` it belongs to, as the reference shim does.

- **`fd`** is a memfd holding `size` bytes of the payload, in the serialization `format` names ([12 — semantic nodes § the payload](12-semantic-nodes.md#the-payload-canonical_v1)). The shim seals it against shrinking, growing and writing **before** sending it, so its bytes cannot change after the core has read them. The core keeps the fd until the `commit`, copies the payload in then, and closes it.
- **`version`** is the shim's own tree serial for this surface, and MUST increase strictly with every `push_tree` on it. It is **not** the view's epoch: the core stamps that ([`vitrin_view.tree_ready`](06-vitrin_view.md#tree_ready-since-2)), and a native app never sees an epoch.
- **`format`** is a [`tree_format`](06-vitrin_view.md#tree_format) value. In version 2 the only one is `canonical_v1`.

**The shim normalizes; the core reads, stores and serves.** No AT-SPI vocabulary and no D-Bus types cross into the core with this message (the epic's normalization split). In E2.1 the core did not parse the payload at all and checked only the envelope. Since P2.2.4 it also **reads** the payload, with the same strict reader every client uses, because it serves deltas between the trees it stores: a tree it could not read could be neither a delta's base nor its result. Reading it before it is latched refuses a bad tree at its source, the shim that sent it, rather than at an observer.

**What a tree costs, and who waits for it.** A `push_tree` costs the core an `fstat` and a 16-byte read, however large the tree. The tree is read once, at the `commit` that latches it, and only the connection that sent it waits:

- The core handles nothing the shim sends after such a `commit` until the `commit` has latched, pixels and tree together. Other connections, input and the dead-man switch do not wait.
- It latches at most one tree per presented frame. A shim that waits for `frame_done`, as [`commit`](#commit) asks, does not notice.
- It bounds the nodes a connection has read per second (the reference core: 131 072, after a burst of one tree at the bound; 256 payload bytes count as a node where that is more). A `commit` over that rate waits. It is not an error.

Until 2026-12-22 the core read every tree at its push, on the thread that serves everyone, and held one per surface until a `commit` that need not come (GHSA-xw4h-mw8h-qx9r).

**Failure modes.** A payload over the size bound, a serial that does not increase strictly, an unsealed fd or one shorter than `size`, or (since P2.2.4) a payload that breaks one of the [full-tree rules](12-semantic-nodes.md#the-payload-canonical_v1) is the log-and-close condition `invalid_tree`. The checks run in that order. The envelope and the payload's 16-byte header are checked at the push, the rest of the payload at the `commit`, from the core's own copy; a `commit` whose tree is refused latches nothing. A `format` that is not a `tree_format` entry fails decoding before any of these, as every out-of-range enum value does, and the core closes the connection as a malformed message.

**Served status.** `push_tree` is **served since P2.1.6** ([#328](https://github.com/vitrin-os/vitrin-os/issues/328)). The reference core checks the envelope above, and at the next `commit` copies the payload in, reads it (since P2.2.4), latches it beside the buffer, and drops it with the surface when the shim connection dies. The first shim that sends it, P2.1.5 ([#327](https://github.com/vitrin-os/vitrin-os/issues/327)), lands with #328, so no shipped shim met a core that did not serve it; it writes every payload within the page's bounds, so none is refused by the read.

### set_tree_source (since 2)

```
set_tree_source(source: uint<tree_source>)
```

Says who produced the tree that the **next** `push_tree` on this surface carries (P2.5.5). It applies to that one `push_tree`: a `push_tree` with no `set_tree_source` since the previous `push_tree` on the surface has no stated producer, and a second `set_tree_source` before a `push_tree` replaces the first.

**Beside the payload, never inside it.** A tree has one `canonical_v1` encoding whoever wrote it. The bytes an app sets through its shim's native extension ([15 — vitrin-semantic-v1](15-vitrin-semantic-v1.md)) and the bytes the shim's accessibility bridge writes for the same tree are equal, which is what makes "one node model from two producers" a byte comparison (C6). So the producer cannot be read from the payload, and putting it there would break the equality it exists to keep.

**Accounting, never authority.** The core counts the nodes of every tree it latches by the producer named for it, and journals the counts when the realm ends: the recorder's `tree_sources` entry, beside `realm_died`. That count is how ★P2.5.5's gate proves that a native app's trees reached the served tree and none of the bridge's did. Nothing the core grants, refuses or serves depends on it. A shim could misname a producer as easily as it could forge a payload, so the count says what the shim said, and the gate reads it beside the shim's own ledger.

**Failure modes.** None of its own. A `source` that is not a `tree_source` entry fails decoding, as every out-of-range enum value does, and the core closes the connection as a malformed message.

**Served status.** Served since P2.5.5. The reference shim sends it before every `push_tree`: `bridge` for a tree its accessibility bridge normalized, `native` for one an app set itself.

### mark_described (since 2)

```
mark_described()
```

Says that, once the **next** `commit` on this surface has latched, the surface's current tree describes the surface's current pixels: every node is drawn where its bounds say. It is pending state like `attach` and `push_tree`, latched by that `commit`; a second one before the `commit` changes nothing.

**Why the core has to be told.** A `commit` with no `push_tree` keeps the current tree, whether the tree did not need to change or is only late. The second is ordinary: an app reached through its accessibility stack draws a scroll first, and the shim learns where the nodes went by reading them again. So from a `commit` that carries the mark on, the core keeps what the [`damage`](#damage) of every later `commit` names, and takes those pixels as **not described** until a `commit` carries the mark again. The pixels left are the ones the tree was said to describe.

**When nothing is described.** Before the first mark, and from any `commit` after which the core cannot tell what the tree still fits, the whole surface is not described until the next mark:

| the `commit` latches | why |
|---|---|
| a buffer with no `damage` named | any pixel may have changed |
| a buffer of another size than the last | the pixels are not the same ones |
| a `dmabuf` buffer | the core holds no copy to compare the damage against |
| a buffer that was not used (a `buffer_done` failure status) | the next frame's damage is against pixels the core never had |
| a tree that does not hold the same nodes, nested alike and with the same `bounds`, as the one before | the new rectangles were never held against the pixels kept |

A tree that changes only words or states leaves the description as it was.

**On a commit of its own.** A `commit` that latches neither a buffer nor a tree may carry the mark. That is how a shim that learns where the nodes are after it sent the pixels says so. Such a `commit` re-presents the current buffer, changes no pixel and no tree, and does not move the view's [epoch](./06-vitrin_view.md#observe_tree-since-2), so it makes no agent's observation stale. A `commit` whose buffer was not used (a `buffer_done` failure status) is not described by its mark.

**What depends on it.** A capture under a [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix), and nothing else. The granted rectangles are cut from the tree, so over pixels the tree does not describe they may lie on another element; those pixels are redacted in such a capture, wherever they are in it. A blinking caret beside the granted element costs that capture nothing, and one inside it costs the caret's own rectangle. A shim that never sends the mark loses such captures and nothing more. Until 2026-12-22 there was no such statement, and a scrolling page's neighbouring element was served (GHSA-mfwp-6fhv-hw52).

**It is the shim's statement**, exactly as the bounds are, and a shim MUST NOT send it for pixels its tree may be older than.

**Failure modes.** None of its own.

**Served status.** Served since 2026-12-22. The reference shim sends it with every `commit` while the app sets its own tree ([15 — vitrin-semantic-v1](15-vitrin-semantic-v1.md)), because the app sets that tree with the `commit` it describes. For a tree of its accessibility bridge it sends it once a re-read of every node's place finds none moved and none in transition, if it began at least 100 ms after the app was free to draw what it had laid out: after the last frame or move, and not while the shim still holds a `wl_surface.frame` callback of the app's (`shim/include/a11y.h`, DESCRIBED).

### push_rows (since 2)

```
push_rows(serial: uint, fd: fd, size: uint, format: uint<vitrin_view.tree_format>)
```

Answers one [`request_rows`](#request_rows-since-2) with the rows the app gave (P2.5.7). It is **not surface state**: no `commit` applies it, it changes no tree, and it does not move the view's epoch. Exactly one `push_rows` or [`decline_rows`](#decline_rows-since-2) answers each `request_rows`, in any order. One that comes after the core stopped waiting is still owed, and the core drops what it holds.

`fd`, `size` and `format` are [`push_tree`](#push_tree-since-2)'s, and the payload is held to the same bounds and [full-tree rules](12-semantic-nodes.md#the-payload-canonical_v1). It has at least one node, and three rules are its own:

1. no node has bounds, and none carries the state `synthetic`;
2. the root stands for the container: its `source_key` is the one the event named;
3. the root's children are the rows, at most `count` of them, each with a row role (`row`, `list_item`, `list_box_option`, `tree_item`), and the *n*-th, counted from 0, has the `position_in_set` `first + n`.

Ids are the payload's own. The core replaces them with ids from `0x80000000` up before it serves the rows ([`rows_ready`](06-vitrin_view.md#rows_ready-since-2)).

**What it costs, and who waits for it.** The core reads the payload off the thread that serves everyone, one at a time for a connection, and bounds the nodes it reads a second as it does for trees, counted apart. So rows never hold up a `commit`.

**Failure modes.** A payload over a bound or breaking a rule is the log-and-close condition `invalid_tree`, whoever wrote it. So a shim checks what its app gives it first, and closes the app's connection rather than losing its own. A serial that names no unanswered `request_rows` is `bad_order`.

### decline_rows (since 2)

```
decline_rows(serial: uint)
```

The other answer: the app does not hand over the rows of that node. A shim sends it at once when it cannot ask (the tree is its accessibility bridge's, the app bound no version of the extension that has rows, or the window that held the node is no longer in front), and when the app itself says so. The core answers the agent `not_offered`, or `gone` if the node has left the tree.

**Failure modes.** A serial that names no unanswered `request_rows` is `bad_order`.

## Events

Neither `frame_done` nor `buffer_done` is a reply to a request in the reply-bearing sense; both are server-originated facts about buffers and pacing. The third event, `request_rows`, is an ask, which the shim answers. `buffer_done`, however, is an exactly-once terminal per `attach` and is the interface's one recoverable-signal carrier (its failure statuses drive the dmabuf-to-shm fallback).

### frame_done

```
frame_done(time_ms: uint)
```

| arg | type | description |
|---|---|---|
| `time_ms` | uint | presentation time in milliseconds, monotonic domain |

The frame-callback relay. Sent after a commit's content has been presented (or, headless, after it would have been). At most one `frame_done` is outstanding per commit, FIFO-correlated. The shim fans this out to its app's `wl_surface.frame` callbacks so the app throttles to the true output cadence.

`frame_done` is deliberately **not** merged with `buffer_done`: buffer reusability and frame pacing are distinct facts that only coincide under copy-in (see `buffer_done`).

### buffer_done

```
buffer_done(buffer_id: uint, status: uint)
```

| arg | type | description |
|---|---|---|
| `buffer_id` | uint | the cookie given in the matching `attach` |
| `status` | uint (enum [`buffer_status`](#buffer_status)) | disposition of that attach |

The terminal disposition of one `attach`. **Exactly one `buffer_done` is delivered per `attach`, in attach order per surface** — including an attach that is superseded by a later attach before any `commit`, which is released promptly (with status `released`) without ever being used. This closes the replaced-attach fd gap: no `attach` can leave a buffer's ownership dangling.

Status `released` means the core (and the GPU) are done with the buffer: the shim, and its app, MAY reuse it. Under version-1 shm copy-in this fires promptly, after the copy; under dmabuf passthrough it fires at GPU-done. It is the same message — only the timing regime changes.

The failure statuses (`import_failed`, `format_unsupported`, `too_large`) mean the buffer was **not** used: the previously committed content remains on screen, and the shim is directed to fall back to shm. Ownership returns in the same breath — a failure status is still a `buffer_done`, so it still counts as the one terminal for that attach. This is the recoverable dmabuf-fallback path: it is the shim-connection analogue of a recoverable refusal, delivered as an event rather than killing the connection.

### request_rows (since 2)

```
request_rows(serial: uint, source_key: string, first: uint, count: uint)
```

| arg | type | description |
|---|---|---|
| `serial` | uint | names this ask; strictly increasing on one connection |
| `source_key` | string | the container's [`source_key`](12-semantic-nodes.md#the-source-key), in lowercase hex (max 510 bytes) |
| `first` | uint | `position_in_set` of the first row asked for, from 0 |
| `count` | uint | how many rows are asked for, 1 to 4096 |

The delivery half of [`vitrin_view.request_rows`](06-vitrin_view.md#request_rows-since-2) (P2.5.7). The shim asks its app for `count` rows from `first` on of one container and answers with one `push_rows` or one `decline_rows` that carries `serial`. It replays no input and changes nothing on screen.

The container is named by its `source_key`, in the spelling [`vitrin_shim_seat.reveal_node`](11-vitrin_shim_seat.md#reveal_node) uses and for the same reason: the key is the shim's own name for the node, handed back unread, so the shim needs no memory of which tree an id came from.

The shim owes the answer for as long as its app does, and sets no time of its own, because the core stops waiting by itself. The core MUST NOT have more than **16** of these unanswered on one surface, and MUST NOT send another while one that it stopped waiting for is unanswered.

**Served status.** Served since P2.5.7. The reference shim asks the front toplevel's app if it bound [`vitrin-semantic-v1`](15-vitrin-semantic-v1.md) at version 2 and set the tree, and otherwise declines. A tree its accessibility bridge wrote is declined too, so the rows of such an app are read by scrolling.

## Enums

### kind

Which kind of fd an `attach` carries.

| entry | value | meaning |
|---|---|---|
| `shm` | 0 | memfd; the core copies pixels in at commit |
| `dmabuf` | 1 | dmabuf; the core imports it zero-copy, single-plane, linear modifier implied |

### buffer_status

The disposition of one `attach`, carried by `buffer_done`.

| entry | value | meaning |
|---|---|---|
| `released` | 0 | the buffer was used (or superseded) and may be reused |
| `import_failed` | 1 | dmabuf import failed; fall back to shm; buffer unused and released |
| `format_unsupported` | 2 | format not usable by the renderer; fall back to shm; buffer unused and released |
| `too_large` | 3 | buffer exceeds the renderer's limits; fall back to shm; buffer unused and released |

### tree_source

Who produced a semantic tree, as `set_tree_source` names it. Value 0 is invalid.

| entry | value | meaning |
|---|---|---|
| `bridge` | 1 | the shim's accessibility bridge, normalized from the app's accessibility stack |
| `native` | 2 | the app itself, through vitrin-semantic-v1, relayed unchanged |

### format (shared, defined elsewhere)

`attach.format` references the [`format` enum defined on `vitrin_view`](./06-vitrin_view.md#format) — DRM fourcc values (`xrgb8888` = 0x34325258, `argb8888` = 0x34325241). The enum lives on `vitrin_view` because the agent-facing capture path defines the canonical pixel-format vocabulary; the shim's supply side reuses it so the two never diverge.

## Failure modes on this interface

Because `vitrin_shim_surface` is a shim-connection interface, it has no fatal-error event. Every protocol violation is a **log-and-close** condition — the core logs a named reason and closes the connection. The named conditions reachable through this interface (`invalid_tree` since version 2):

| condition | triggered by |
|---|---|
| `invalid_buffer` | `attach` with geometry inconsistent with the fd's actual size, a zero dimension, or a stride overflow |
| `bad_order` | `damage` or `commit` against a never-attached surface; an unknown `buffer_id`; re-attaching a `dmabuf` `buffer_id` that has not yet received `buffer_done`; *(since 2)* `push_rows` or `decline_rows` with a serial that names no unanswered `request_rows` |
| `invalid_tree` *(since 2)* | `push_tree` with a payload over the size bound, a serial that does not increase strictly, an unsealed fd or one shorter than `size`, or (since P2.2.4) a payload that breaks a full-tree rule of [12 — semantic nodes](12-semantic-nodes.md#the-payload-canonical_v1), found at the `commit` that would latch it; `push_rows` with a payload that breaks any of these or one of [its own three rules](#push_rows-since-2) |
| `resource_exhausted` | a `commit` past the core's bound on commits whose `frame_done` it has not sent yet |

These are conditions a correct shim can always avoid, so they are treated like a client's own object-graph violation — not a recoverable refusal. The dmabuf-import path does have a recoverable outcome, but it is delivered as `buffer_done(status ≠ released)`, not as a connection death.

## Flows

The one canonical scenario that exercises this interface is the shim frame loop (the shim spawn → attach/damage/commit → frame-done loop, milestone M1.2). Direction key: `S→C` = shim→core, `C→S` = core→shim.

### Flow g — shim frame loop (shm copy-in)

```
1.  [core forks the shim with an inherited socketpair; realm identity assigned at fork]
2.  C→S  vitrin_shim_session.configure(realm="realm-0", width=1280, height=800)
3.  S→C  vitrin_shim_session.create_surface(surface=new_id)
4.  [shim's app connects to the shim's private Wayland socket and commits a buffer]
5.  S→C  vitrin_shim_surface.attach(buffer_id=1, fd=<memfd>, kind=shm, format=xrgb8888, width, height, stride)
6.  S→C  vitrin_shim_surface.damage(x, y, width, height)      [repeat per damaged rect]
7.  S→C  vitrin_shim_surface.commit()
8.  [core copies the buffer in and composites the realm view]
9.  C→S  vitrin_shim_surface.buffer_done(buffer_id=1, status=released)   [prompt: copy is done]
10. C→S  vitrin_shim_surface.frame_done(time_ms=…)                       [shim fires wl_surface.frame]
11. [loop steps 4–10 per app frame]
```

Steps 9 and 10 are two distinct facts: `buffer_done(released)` says the buffer is reusable; `frame_done` paces the app. Under copy-in they arrive close together, but they are never merged.

### Flow g′ — dmabuf variant with import failure

```
5.  S→C  vitrin_shim_surface.attach(buffer_id=1, fd=<dmabuf>, kind=dmabuf, format, width, height, stride)
6.  S→C  vitrin_shim_surface.commit()
7.  C→S  vitrin_shim_surface.buffer_done(buffer_id=1, status=import_failed)
8.  [shim falls back to shm: re-attach the same content as kind=shm and commit again]
```

The previously committed content stays on screen through the failure; the shim's fallback is a normal shm `attach`/`commit`. On a successful dmabuf import, step 7 is instead `buffer_done(buffer_id=1, status=released)`, fired at GPU-done rather than promptly.

### Related — shim death (scenario (h))

If the shim is killed mid-loop, the socketpair reaches EOF. The core closes every buffer fd it still holds for this surface (no fd leak), drops the surface, and — on the agent side — answers the next `vitrin_view.capture_frame` with `vitrin_grant.refused(observe, no_surface)`. No further `vitrin_shim_surface` message is delivered; the connection is gone.

## Growth

Version 1 freezes the three request signatures and the two event signatures forever; growth is [additive](./00-conventions.md#74-growth-rules-wayland-style). The named version-2+ seams for this interface:

- **The semantic tree** *(landed at version 2, P2.1.2)*. `push_tree` appended at request opcode 3, as double-buffered surface state that `commit` latches. E2.5's native path relays a native app's tree through this same request, so "one node model from two producers" is a byte comparison of two `push_tree` payloads (C6). The app hands its shim that tree over [`vitrin-semantic-v1`](./15-vitrin-semantic-v1.md) (P2.5.1), a Wayland extension the shim serves; nothing on this interface changes for it. The one thing the payload cannot say, which of the two producers wrote it, arrived beside it at P2.5.5: `set_tree_source`, appended at request opcode 4, with its `tree_source` enum. Whether the tree fits the pixels, which the payload cannot say either, is `mark_described`, appended at request opcode 5.
- **Rows an app has not drawn** *(landed at version 2, P2.5.7)*. The event `request_rows` at opcode 2, and the two requests that answer it, `push_rows` and `decline_rows`, at opcodes 6 and 7. A separate pair rather than a `push_tree` with a flag, because rows are not surface state: a `commit` must not latch them, and no capture shows them.

- **Explicit dmabuf modifiers and multi-planar formats.** Version 1's `attach` is single-plane with a linear modifier implied — deliberately no modifier or plane-count argument. Richer buffers arrive as a since-gated *parameter builder* request (linux-dmabuf precedent): a small object accumulates one fd per message, so the one-fd-per-message framing invariant never becomes a wall. `attach` itself is untouched.
- **The `kind`, `format`, and `buffer_status` enums are open.** New fd kinds, pixel formats, and failure dispositions are appended with immutable values; nothing shifts. `format` is shared with `vitrin_view`, so a format added there is available here automatically.
- **The `dmabuf` path is already present.** No signature changes when zero-copy passthrough becomes the common case — only the timing regime of `buffer_done(released)` changes (prompt under copy-in, GPU-done under passthrough), which the wire already accommodates.
