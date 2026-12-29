# vitrin-semantic-v1 — an app's own semantic tree

**Protocol:** `vitrin_semantic_v1`, a **Wayland** protocol · **Interfaces:** `vitrin_semantic_manager_v1` (version 2, 2 requests) and `vitrin_semantic_surface_v1` (version 2, 3 requests and 1 event) · **Served by:** the shim, to the app it hosts · **IDL:** [`protocol/vitrin-semantic-v1.xml`](../../protocol/vitrin-semantic-v1.xml) · **Writing a client:** [the conformance page](15-vitrin-semantic-v1-conformance.md)

> **This is not a page of the Vitrin wire.** Every other interface page in this
> directory describes `protocol/vitrin-v0.xml`, which a principal or a shim
> speaks to the core over the framing of the [conventions page](./00-conventions.md).
> This page describes a Wayland extension that an **app** speaks to its
> **shim**, over the shim's Wayland socket, in Wayland's own framing, object
> model and error rules. None of the conventions page's wire rules apply to
> it. Where this page and the XML's `<description>` text disagree, **the XML
> wins**.

## Purpose

An app that builds its own description of its window (a toolkit with an
accessibility tree of its own, such as AccessKit's) can hand that description
to Vitrin directly, as a semantic tree set beside each buffer. Nothing reads
the app's accessibility stack on this path, so an agent can reach the app by
`find(role, name)` with the shim's accessibility bridge switched off (plan
E2.5, PRD §5.2). It is the path Phase 4's toolkit backends take.

## Why the shim serves it, and not the core

**Two carriers, one encoding.** The tree reaches the core in exactly one way,
[`vitrin_shim_surface.push_tree`](./10-vitrin_shim_surface.md#push_tree-since-2),
whether the shim built it from the app's accessibility stack or the app built
it itself. This protocol is the second carrier's first leg, from the app to
its shim, and it carries **the same bytes**: the
[`canonical_v1` payload](./12-semantic-nodes.md#the-payload-canonical_v1).
Because that format is canonical, one tree has exactly one encoding, and the
shim relays a native payload unchanged. Byte-equality of the two producers'
upstream output is what makes "one node model" a test result rather than a
claim ([plan](../plan/02-phase-2-semantic-epochs.md) §1, C6).

**An app never holds a core socket.** The extension is a global the **shim**
advertises on its private Wayland socket, beside `wl_compositor` and
`xdg_wm_base`, because an app that held a socket to the core would break the
spawn model (the core spawns the shim, and the shim forks the app) and the
no-app-rewrites invariant in one stroke. The app talks to its compositor, as
every Wayland client does. The compositor happens to be a shim.

**An app never sees an epoch.** The PRD's sketch,
`scene.push_tree(surface, tree, epoch)`, names an epoch, and it is the core's,
not the app's: the core stamps the view's epoch on what it serves, and it
re-stamps a stored tree when the view's geometry changes. An app does not set
its tree again because its window moved.

## vitrin_semantic_manager_v1

The global. A client binds it once and asks for one
`vitrin_semantic_surface_v1` per `wl_surface` it describes.

### destroy

```
destroy()                                                       destructor
```

Destroys the manager. The objects it created are unaffected.

### get_semantic_surface

```
get_semantic_surface(id: new_id<vitrin_semantic_surface_v1>, surface: object<wl_surface>)
```

Creates the object through which the client sets the semantic tree of one
`wl_surface`. A `wl_surface` has at most one; asking for a second while the
first exists is the protocol error `surface_exists`. The object's version is the
version the client bound the manager at.

Any `wl_surface` may have one, with or without a role. **A shim relays only the
tree of an `xdg_toplevel`'s surface.** A window is described
by its toplevel, and a window's popups and subsurfaces are nodes of its
toplevel's tree, in the toplevel's coordinates (below). A tree set on any
other surface is held and never relayed.

### Errors

| Error | Value | When |
|---|---|---|
| `surface_exists` | 0 | `get_semantic_surface` for a `wl_surface` that already has a `vitrin_semantic_surface_v1` |

## vitrin_semantic_surface_v1

The semantic tree of one `wl_surface`.

**Tree state is double-buffered**, exactly like a buffer. `set_tree` stages a
pending tree, and the `wl_surface`'s next `commit` makes it current together
with the buffer and damage committed with it, so a current tree never
describes pixels that are not on screen. A `commit` with no `set_tree` since
the previous one keeps the current tree. A second `set_tree` before a `commit`
replaces the pending one. This is `push_tree`'s own shape on the Vitrin wire,
where it is double-buffered beside `attach` and `damage` and latched by
`commit` (P2.1.2 adopted it from this epic for that reason).

### set_tree

```
set_tree(fd: fd, size: uint, format: uint<format>)
```

| arg | type | description |
|---|---|---|
| `fd` | fd | a memfd holding the payload, sealed |
| `size` | uint | payload length in bytes |
| `format` | uint (enum [`format`](#format)) | the payload's serialization |

Stages a tree for the `wl_surface`'s next `commit`.

**The fd.** A memfd holding `size` bytes of a payload in `format`. The client
seals it with `F_SEAL_SHRINK`, `F_SEAL_GROW` and `F_SEAL_WRITE` before
sending it, so its bytes cannot change after the shim has read them, and a
shim may then relay the fd itself. These are the seals `push_tree` requires
of the shim; asking them of the app is what lets the relay be the same
object. A file that is not a memfd, an fd missing one of the three seals, or
a file shorter than `size` is the protocol error `invalid_fd`. The shim reads
the payload when it receives the request and keeps nothing of the fd beyond
what it relays. The client may close its copy as soon as the request is sent.

A client writes the payload, then seals:

```c
int fd = memfd_create("tree", MFD_CLOEXEC | MFD_ALLOW_SEALING);
write(fd, payload, size);                 /* all of it; loop on a short write */
fcntl(fd, F_ADD_SEALS, F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE);
vitrin_semantic_surface_v1_set_tree(semantic, fd, size,
                                    VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1);
close(fd);
```

`F_SEAL_WRITE` fails with `EBUSY` while a writable shared mapping of the file
exists, so a client that wrote the payload through `mmap` unmaps it first.

**The coordinates.** The payload's bounds are in the **window's coordinates**:
the origin is the top-left corner of the toplevel's window geometry
(`xdg_surface.set_window_geometry`, or the surface's own origin if the client
set none), and the unit is the surface-local unit. `push_tree`'s bounds are in
the buffer coordinates of the shim's upstream surface. A shim whose layout
does not make those two spaces equal translates every record's bounds and
encodes the tree again before relaying it. **The reference shim's layout makes
them equal**: one maximized toplevel at the view's origin, placed by its
window geometry, with no server-side decorations and an output scale of 1
(`shim/src/xdg.c`). So it relays the bytes unchanged. This is the same
reasoning that lets the accessibility bridge send AT-SPI's window
coordinates as they are (`shim/include/a11y_norm.h`, bounds).

**What the shim checks.** The shim checks the payload when it receives it, so
a violation is an error on the request that caused it and never a surprise at
a later `commit`. It checks every rule the
[payload page](./12-semantic-nodes.md#the-payload-canonical_v1) states for a
full tree:

- `magic` and `format`, and a length that is exactly what the header and the
  records' `record_len` fields account for;
- the bounds: at most 16 MiB, at most 65 536 nodes, at most 64 states and 64
  properties a node;
- nonzero, strictly ascending ids; a `root` that is a record's id, or `0` for
  the empty tree; one tree with no cycle, every node reachable from `root`;
- strictly ascending states and property ids, values that are entries of
  their enums, and strings of valid UTF-8 within their bounds.

Three rules are this protocol's own. Each is a rule that a shim relaying the
bytes unchanged must itself keep, so it is held at the app's door:

1. **A node carries only `name`, `description`, `value` and `source_key`**, and
   the four properties below that version 2 adds.
   The payload page lets a *reader* skip a property id it does not know. A
   *producer* on this path may not send one, because the shim relays what it
   receives and the meaning of an id unallocated today is not the app's to
   choose. `confidence` (`0x8000`) is not among them: it is the inference
   confidence of a synthetic node (E2.4). **Since version 2** a node may also
   carry `position_in_set`, `size_of_set`, `row_count` and `children_omitted`,
   which say [what of a list is not in the
   tree](./12-semantic-nodes.md#rows-that-are-not-in-the-tree). On an object of
   version 1 they are still `invalid_tree`.
2. **No two records carry the same `source_key`.** The payload page says a
   shim MUST NOT send a duplicate, and a shim relaying unchanged bytes can
   only keep that by refusing one.
3. **No node carries the state `synthetic`** (`0x8001`). It says the node was
   inferred from pixels rather than reported by its app, which a tree its
   app wrote can never be.

A payload that breaks any rule is the protocol error `invalid_tree`, and no
part of it is relayed. A `format` that is not an entry of [`format`](#format)
is the protocol error `invalid_format`, checked first, before the fd is read.
Then `size` is checked against the 16 MiB bound, also before the fd is read,
so a `size` over it is `invalid_tree` whatever the fd holds. Then the fd is
checked (`invalid_fd`), and then the payload. The order decides the error only
for a request that breaks two rules at once.

**`source_key` is the client's name for a node's object.** On this path the
key is the client's own: the bytes of an AccessKit `NodeId`, for example,
compared only for equality. A client SHOULD give each node a key that stays
the same for as long as the object it names lives, because the core uses
equal keys, with equal roles, as evidence that two trees hold the same node
([12 — the source key](./12-semantic-nodes.md#the-source-key)), and identity
that survives a repaint is what lets an agent hold a node across
observations. A node without a key is still a valid node; the core then has
only its role, place and position in the tree to go on.

**`in_transition` is the client's to set.** On the accessibility path the
shim infers it, from a relayout sweep that finds a node moved. A toolkit knows
when it is animating a node, so on this path it says so, from the frame that
starts the animation until the frame it settles in. An actuation aimed at such
a node is answered `stale`, with the core's estimate of when it will settle.

### rows_requested

*Event, since version 2.*

```
rows_requested(serial: uint, container: array, first: uint, count: uint)
```

| arg | type | description |
|---|---|---|
| `serial` | uint | names this ask; `set_rows` carries it back |
| `container` | array | the `source_key` of the container's node, 1 to 255 bytes |
| `first` | uint | `position_in_set` of the first row asked for, from 0 |
| `count` | uint | how many rows are asked for, 1 to 4096 |

Asks the app for the `count` rows from `first` on of one container: a list, a
table, a tree, or a row that has rows of its own (P2.5.7). An app draws a long
list a few rows at a time, and its tree describes what it draws. It knows the
other rows all the same. This is how an agent that may only observe reads them,
with nothing on screen moving; UI Automation's name for the same idea is a
virtualized item. The client answers with one [`set_rows`](#set_rows).

**Binding version 2 is the offer.** A shim never sends this event to a client
that bound version 1, and such a client works exactly as before: its long lists
are read by scrolling them. An app that binds version 2 for the row properties
only answers every ask with the empty tree.

**The container is named by the client's own key**, the `source_key` it gave the
node in a tree it set on this surface, handed back unread. The list may have
changed since that tree. The client answers for the list as it is now, and for a
key it no longer holds with the empty tree.

**The client owes the answer whenever it can give it.** Whoever asked stops
waiting after some seconds (5 in the reference core) and is told that the app did
not answer. An answer that comes later is still owed and is no error, but nobody
receives it, and the client is asked nothing more until it has come. The answer
is owed in the same way when an ask is given up for another reason, such as
another window coming to the front, but then there may be new asks before it. At
most 16 of these are unanswered on one object at a time.

### set_rows

*Request, since version 2.*

```
set_rows(serial: uint, fd: fd, size: uint, format: uint<format>)
```

Answers one `rows_requested`: it hands the rows over, or says there are none to
hand over. Every `rows_requested` is answered by exactly one `set_rows`, in any
order. A serial that names no ask of this object still unanswered is the protocol
error `invalid_serial`, checked first.

**An answer is not surface state.** It is not staged, no `wl_surface.commit`
applies it, and it neither replaces nor changes the surface's current tree. A
client answers from its own data and does not draw, scroll or otherwise change
its window because it was asked.

`fd`, `size` and `format` are [`set_tree`](#set_tree)'s, checked in the same
order and refused with the same errors, and the payload is held to every rule
`set_tree` states, the bounds on bytes, nodes and shape among them. It is one of
two:

- **The empty tree** says that the client does not hand over the rows of the node
  it was asked about: it holds none by that key, or it draws all of them anyway.
- **Otherwise the root stands for the container.** It carries the container's key
  as `source_key`, and SHOULD carry its total (`size_of_set`, or `row_count` for
  a table, a grid or a tree grid). Its children are the rows, at most `count` of
  them and nothing else, in order and without a gap: each has the role `row`,
  `list_item`, `list_box_option` or `tree_item`, and the *n*-th, counted from 0,
  has the `position_in_set` `first + n`. What a row holds, such as its cells, is
  below it.

**Fewer rows than asked for is no error.** The list may end there, or the rest
may not fit the payload's bounds or not be at hand. The asker asks again from
where the answer stopped. A root with no children says there is no row to hand
over from `first` on.

**No node has bounds, the root included.** That is what marks the rows as not
drawn. A row that is on screen now is handed over without bounds too, because an
answer says nothing about the screen. A client SHOULD give a row the
`source_key` it has, or will have, in a tree.

A payload that breaks any of these rules is the protocol error `invalid_tree`,
and no part of it is relayed.

### destroy

```
destroy()                                                       destructor
```

Destroys the object. A tree set and not yet committed is discarded. At the
`wl_surface`'s next `commit` the surface has no tree: if it is the front
toplevel's (below), the shim relays the empty tree for it at that `commit`.
After that, what the shim relays for the surface is what it relays for a
surface that never had this object.

### Errors

| Error | Value | When |
|---|---|---|
| `no_surface` | 0 | a request other than `destroy` after the `wl_surface` was destroyed |
| `invalid_format` | 1 | the `format` of a `set_tree` or `set_rows` is not an entry of [`format`](#format) |
| `invalid_fd` | 2 | its `fd` is not a memfd, lacks `F_SEAL_SHRINK`, `F_SEAL_GROW` or `F_SEAL_WRITE`, or holds fewer than `size` bytes |
| `invalid_tree` | 3 | its payload breaks a full-tree rule of the payload page, one of `set_tree`'s three own rules or, in a `set_rows`, one of [`set_rows`](#set_rows)'s |
| `invalid_serial` *(since version 2)* | 4 | `set_rows`'s `serial` names no `rows_requested` of the object that is still unanswered |

These are Wayland protocol errors: `wl_display.error`, then the client's
connection is closed. Each is a condition the client could have known and
avoided, which is also the line the Vitrin wire draws between fatal and
recoverable failures ([conventions §5.1](./00-conventions.md#51-the-razor)).

### format

| Entry | Value | Meaning |
|---|---|---|
| `canonical_v1` | 1 | the canonical length-prefixed serialization of [12 — semantic nodes](./12-semantic-nodes.md#the-payload-canonical_v1) |

The values are [`vitrin_view.tree_format`](./06-vitrin_view.md#tree_format)'s,
so the shim relays `format` unchanged. A new serialization is a new entry with
its own value, whose `since` names the interface version that accepts it;
`canonical_v1` never changes. Value 0 is invalid.

## Which tree reaches the core

**The front toplevel's.** The shim has one upstream surface, onto which it
composes every window of its app, and relays one tree for it: the current
tree of the **front toplevel**, which is the one the shim's own focus rule
puts in front, the most recently mapped `xdg_toplevel` that is still mapped.
In the reference shim's layout every toplevel is maximized at the view's
origin, so the front toplevel is the one whose pixels are on screen, and a
tree of any other toplevel would describe pixels that are not.

**Never mixed.** While the front toplevel's surface has a
`vitrin_semantic_surface_v1`, its trees are the only trees the shim relays. The
shim never merges them with, substitutes for them, or adds to them a tree from
another source, its accessibility bridge included. "Zero accessibility-bridge
involvement" (E2.5's exit criterion) is therefore a property of the protocol.
A test checks it with a core-side count of bridge-sourced nodes. The payload
must stay byte-equal between the two producers, so the producer travels beside
it: the shim sends `vitrin_shim_surface.set_tree_source` (`bridge` or `native`)
right before each `push_tree` (P2.5.5,
[page 10](10-vitrin_shim_surface.md#set_tree_source-since-2)), and the core
counts the trees it latches, and their nodes, by that name. The count is
journaled as `tree_sources` when the realm ends.

**At most once per commit.** The shim relays a tree at most once per `commit`
of the surface, and it need not relay a tree byte-identical to the one it
relayed last. A client may therefore set its tree on every commit, which is
what a toolkit that rebuilds its tree each frame does, at no cost upstream.
The relayed tree rides the first upstream `commit` that carries the pixels
committed with it, or an upstream `commit` of its own if those pixels changed
nothing on screen. "At most" is literal: the shim relays the current tree when
its next upstream `commit` goes, so a tree that a later commit overtook before
then is never relayed. A client that needs every tree upstream commits again
only after the previous commit's frame callback.

**Before the first tree.** While the front toplevel's surface has the object
and has set no tree, the shim relays the empty tree for it: the object is the
surface's word that it describes itself, so the bridge stops at once rather
than at the first `set_tree`.

**When another toplevel comes to the front**, the shim relays that toplevel's
current tree, if it has one, at the next upstream `commit`. If it has none and
the tree the shim relayed last was a tree of this interface, the shim relays
the empty tree, so a tree upstream never describes a window that is no longer
in front. After that empty tree, as after a `destroy`, the shim relays for the
new front what it relays for an app that never bound the global: its
accessibility bridge's next tree.

**`push_tree`'s `version` is the shim's.** It is the shim's own tree serial
for its upstream surface, strictly increasing, and the shim assigns it. The
app's request carries none.

### Flow — one frame of a native app

```
app → shim   wl_surface.attach(buffer)
app → shim   wl_surface.damage_buffer(…)
app → shim   vitrin_semantic_surface_v1.set_tree(fd, 70, canonical_v1)
                                      [shim reads and checks the 70 bytes]
app → shim   wl_surface.commit()      [buffer and tree become current together]
                                      [shim composes the frame]
shim → core  vitrin_shim_surface.attach(…)
shim → core  vitrin_shim_surface.damage(…)
shim → core  vitrin_shim_surface.push_tree(fd, 70, 7, canonical_v1)
                                      [the same 70 bytes; version 7 is the shim's serial]
shim → core  vitrin_shim_surface.commit()
```

With the payload page's one-button example ("OK" at (10, 20), 80 × 30), the
70 bytes the app writes are the 70 bytes the core reads. The next frame, if
its tree is the same, is the same flow without `push_tree` on the second leg.

Every `commit` the shim sends while the app sets its own tree also carries
[`mark_described`](10-vitrin_shim_surface.md#mark_described-since-2) (left out
above): the app has said with its own `wl_surface.commit` that this tree
describes this frame. A capture under a `node:` grant depends on it, so an app
that moves an element and keeps its old tree shows that grant whatever is now
at the old place.

### Flow — rows that are not drawn (since version 2)

```
core → shim  vitrin_shim_surface.request_rows(3, "6c697374", 7000, 200)
shim → app   vitrin_semantic_surface_v1.rows_requested(3, "list", 7000, 200)
app → shim   vitrin_semantic_surface_v1.set_rows(3, fd, 18432, canonical_v1)
                                      [shim reads and checks the bytes]
shim → core  vitrin_shim_surface.push_rows(3, fd, 18432, canonical_v1)
                                      [the same bytes; no commit on either leg]
```

The shim asks the **front toplevel's** app, the one whose tree the core holds,
and carries the core's serial through. It answers for the app with
`vitrin_shim_surface.decline_rows` when it cannot ask: the front toplevel has no
`vitrin_semantic_surface_v1`, or one of version 1, or it goes away, or stops
describing its surface, with the ask still open. The empty tree is relayed as
`decline_rows` too.

## What the tree confers, and what it does not

**Nothing on the app.** The tree is the app's statement about its own window.
It grants the app nothing, and it reaches only the app's own realm view.

**It is what a `node:` grant is scoped by, and it is exactly as trustworthy as
the app.** A [`node:` grant](04-vitrin_grant.md#the-node-resource-prefix)
names a node of a tree, so an app that lied in its tree (naming its card
number field `name`) would move what such a grant covers. That is true of the
accessibility path too, whose tree the app also writes: an app already decides
what its widgets say about themselves and where its input goes, so a native
tree gives it no lever it lacked. What the core owns on both paths is node
identity. A key the app supplies is evidence the core weighs, never an id it
adopts, and an ambiguous match invalidates the node rather than picking one
([plan](../plan/02-phase-2-semantic-epochs.md) §1, C8).

**The core still reads every tree it stores**, with the strict reader every
client uses ([push_tree](./10-vitrin_shim_surface.md#push_tree-since-2)). The
shim's checks keep a misbehaving app from closing its own shim's core
connection. They do not replace the core's.

## Served status

**Served by the shim, read by the core, and gated (★P2.5.5).** This page and
the XML are P2.5.1. The reference shim advertises `vitrin_semantic_manager_v1`
to every app from P2.5.2 (`shim/src/semantic.c`), holds each payload to the
rules above and relays the front toplevel's trees as `push_tree`. Its evidence
is `shim/tests/acceptance/native_tree.sh`, a **component** test against the
shim's mock core: one `push_tree` per commit whose tree changed, none for one
that did not, each in its frame's order, and every malformed request a protocol
error on the app's connection with nothing relayed.

The core's half is P2.5.3. A relayed tree takes the path every `push_tree`
takes: the core reads it whole, latches it at the commit, and serves it with
`synthetic` clear, since the core sets that state on no node it is handed.
P2.5.3 makes the read safe against the tree it cannot trust. The payload's
16-byte header is checked against the bounds before the core allocates for the
payload. The reader and the core's walks over a stored tree are iterative, so
the deepest legal tree, a 65,536-node chain, is latched and served without
recursion. A refused tree is journaled as `tree_refused` with its rule, before
the `realm_died` its `invalid_tree` causes. Its evidence is component tests in
`crates/vitrin-core/src/semantic/` and `crates/vitrin-core/src/session.rs`: a
10^6-node tree and a 10^5-deep one are each refused for a measured peak-RSS
delta under 8 MB, and a cycle in child links is refused rather than followed.
There is also a fuzz target, `fuzz/fuzz_targets/tree_decode.rs`.

The first app that binds the global is P2.5.4's
[`examples/native-demo/`](../../examples/native-demo/README.md), an egui form
that sets egui's AccessKit tree beside every buffer. `cargo xtask native-demo`
runs it under a bare shim, with no core: its four controls are named, its tree
is the same bytes over 100 repaints, and the shim's ledger shows that tree
relayed once and found unchanged 100 times, with none refused. That is a
component check of the app against the real shim.

The spec's reference client is P2.5.6's
[`shim/tests/native_tree_minimal.c`](../../shim/tests/native_tree_minimal.c): at
most 300 lines of C written only from the XML and the
[conformance page](15-vitrin-semantic-v1-conformance.md), sharing no code with
the demo. `native_tree.sh` passes against it (`meson test native-tree-minimal`),
which is the evidence that the page and the XML are enough to write a client. It
binds version 1, so it is also the evidence that such a client works as it did
before version 2. The questions writing it raised are answered in that
page's §5.

The mock-free gate is ★P2.5.5's
[`tests/integration/test_real_native_tree.py`](../../tests/integration/test_real_native_tree.py):
the shipped `vitrind`, the shipped shim and that app, driven by the real SDK.
The shim runs with its accessibility bridge switched off
(`VITRIN_SHIM_A11Y=off`, recorded in its ledger as `a11y-bridge: off`). The
agent fills the form with `find(role, name)` and node-addressed acts under
`expected_epoch` only, and the app's receipt names exactly the text typed. The
core's `tree_sources` entry then shows the served trees came from the app:
`bridge_nodes=0`, native nodes above zero. The gate's own source is parsed to
show the agent's path names no pixel.

**Rows an app has not drawn** (`rows_requested`, `set_rows`) are served since
P2.5.7. [`examples/native-demo/`](../../examples/native-demo/README.md) answers
them for its list of 10,000 rows. The shim's half is held by
`shim/tests/acceptance/native_tree.sh`, with the shim's mock core asking, and the
whole path by
[`tests/integration/test_real_native_rows.py`](../../tests/integration/test_real_native_rows.py):
the shipped `vitrind`, the shipped shim, that app and the real SDK, reading rows
7,000 to 7,199 with `observe` alone.

## Growth

Wayland's rules, not the Vitrin wire's: a request or event is appended with a
`since` naming the interface version that adds it, and the interface's
`version` attribute rises with it. A change that cannot be appended is a new
protocol, `vitrin_semantic_v2`, never a change to this one. The named seams:

- **Another serialization** is a new [`format`](#format) entry and an
  interface version that accepts it. Until a shim advertises that version, a
  client sends `canonical_v1`.
- **More properties.** `set_tree`'s rule 1 names the properties each version
  accepts. A property id the payload page allocates later is accepted from
  the interface version that says so, as version 2 did for the four that
  describe a list.
- **A refusal the app can read.** The one event, `rows_requested`, is an ask.
  Nothing tells an app of a failure it could not have avoided, because there is
  none yet. A recoverable answer (for example, telling the app that its tree is
  not being served) would be a new event with a `since`.
- **Finding a row by its text.** `rows_requested` asks by position. An app that
  can search its own data could be asked for the position of a match, in an event
  and a request of their own.

## Version history

| Interface version | Change |
|---|---|
| 1 | P2.5.1: `vitrin_semantic_manager_v1` (`destroy`, `get_semantic_surface`) and `vitrin_semantic_surface_v1` (`destroy`, `set_tree`), the `format` enum with `canonical_v1` |
| 2 | P2.5.7: `rows_requested`, `set_rows` and the error `invalid_serial`; `set_tree` accepts `position_in_set`, `size_of_set`, `row_count` and `children_omitted` |

## License

This page is prose describing `protocol/vitrin-semantic-v1.xml` (Apache-2.0)
and is licensed under [CC BY 4.0](../../LICENSE-CC-BY-4.0), per decision
D-005, like every page under `docs/protocol/`. See the repository root
[`NOTICE`](../../NOTICE) for the full license split.
