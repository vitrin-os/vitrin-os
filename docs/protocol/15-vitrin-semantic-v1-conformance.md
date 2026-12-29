# vitrin-semantic-v1 conformance — writing a native tree client

**Companion to** [15 — vitrin-semantic-v1](15-vitrin-semantic-v1.md) · **For:** a
toolkit or app author writing the client half, and a shim author checking the
server half · **IDL:** [`protocol/vitrin-semantic-v1.xml`](../../protocol/vitrin-semantic-v1.xml)

This page and the XML are enough to write a client that hands its own semantic
tree to a Vitrin shim. That is a claim with evidence:
[`shim/tests/native_tree_minimal.c`](../../shim/tests/native_tree_minimal.c), a
client of at most 300 lines written from this page and the XML only (P2.5.6). It
shares no code with `examples/native-demo/`, and it passes the shim's native-tree
acceptance test, `shim/tests/acceptance/native_tree.sh`: `meson test
native-tree-minimal` runs that script with this client in place of its own, and
`native-tree-minimal-size` holds the file to its 300 lines. It binds version 1.
The rows of version 2 (§1 step 8, and cases 28 to 35) are run by the script's own
client, `shim/tests/semantic_client.c`. Where this page
and page 15 disagree, **page 15 wins**, and where page 15 and the XML disagree,
**the XML wins**. This page restates; it does not add rules.

It is a Wayland extension, not a page of the Vitrin wire: the app speaks it to
its shim over the shim's own Wayland socket, with Wayland's framing and errors.

## 1. The client, step by step

1. **Connect and bind.** From the registry, bind `wl_compositor`, `wl_shm`
   and `xdg_wm_base` at the versions you use, and
   `vitrin_semantic_manager_v1` at version 1, or at version 2 if the app will
   answer for the rows of its lists (step 8). A shim
   advertises the manager to every app it hosts. If it is absent, the app is
   not running under a Vitrin shim, and it simply sets no tree.
2. **Make a window.** Create a `wl_surface`, give it the `xdg_toplevel` role,
   commit once with no buffer, wait for `xdg_surface.configure`, and
   `ack_configure` it. These are xdg-shell's rules, not this protocol's.
   Answer `xdg_wm_base.ping` with `pong`.
3. **Ask for the semantic object.** `get_semantic_surface(id, surface)` once
   for the window's `wl_surface`. It may come before or after the role. A
   second one for the same `wl_surface`, while the first exists, is the error
   `surface_exists`.
4. **Each frame: tree, then commit.** Encode the tree (§2), put it in a sealed
   memfd, and send `set_tree(fd, size, canonical_v1)`; then attach, damage and
   commit as usual. The tree is double-buffered like the buffer: it becomes
   current at the next `commit`, together with whatever that commit carries. A
   second `set_tree` before the commit replaces the first. A commit with no
   `set_tree` keeps the current tree. You may set the tree on every commit,
   identical or not; a shim relays one only when it changed. A shim relays
   **at most** one tree per commit, so a tree that your next commit overtakes
   before the shim's frame goes upstream may never reach the core. A client
   that needs every tree seen, as a test does, commits again only after the
   previous commit's `wl_surface.frame` callback.
5. **The memfd.** Create it with `MFD_ALLOW_SEALING`, write all `size` bytes,
   add the seals `F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE`, send it, then
   close your copy. If you wrote through `mmap`, unmap first: `F_SEAL_WRITE`
   fails with `EBUSY` while a writable shared mapping exists.
6. **Coordinates.** Bounds are in the window's coordinates: the origin is the
   top-left of the toplevel's window geometry (or the surface origin if you
   set none), in surface-local units.
7. **Stop describing.** `destroy` the semantic object, then commit. At that
   commit the surface has no tree; if it is the front window, the shim relays
   the empty tree for it.
8. **Rows you do not draw (version 2 only).** A client that bound version 2 is
   sent `rows_requested(serial, container, first, count)` when an agent wants
   rows of a list, and owes one `set_rows(serial, fd, size, canonical_v1)` for
   each. `container` is the `source_key` you gave the list's node. Answer from
   your data, in the same payload and the same kind of memfd as a tree: a root
   with that `source_key` and, below it, the rows from `first` on, at most
   `count`, each with a row role and its `position_in_set`, and **no bounds on
   any node**. Send fewer when the list ends or the rest does not fit. Send the
   empty tree for a node whose rows you do not hand over. Do not draw, scroll or
   commit because you were asked. An app that does not want any of this binds
   version 1 and is never asked.

Every refusal is a Wayland protocol error: `wl_display.error` names the object
and the code, and the connection is closed. There are no recoverable answers.

## 2. The payload: `canonical_v1`, byte by byte

All integers are little-endian. There is no padding. One tree has exactly one
encoding.

**Header**, 16 bytes:

| Offset | Field | Type | Value |
|---|---|---|---|
| 0 | `magic` | 4 bytes | ASCII `VTRE` |
| 4 | `format` | u32 | `1` |
| 8 | `node_count` | u32 | number of records that follow |
| 12 | `root` | u32 | the root record's `id`; `0` if and only if `node_count` is `0` |

**Records**, `node_count` of them, in strictly ascending `id`:

| Field | Type | Rule |
|---|---|---|
| `record_len` | u32 | bytes in the record after this field |
| `id` | u32 | nonzero, unique in the payload |
| `role` | u32 | a `node_role` value: `0` to `181` (`window` is 133, `button` 18, `label` 3, `text_input` 17; the XML of the Vitrin wire, `protocol/vitrin-v0.xml`, lists all 182 under `vitrin_view.node_role`) |
| `record_flags` | u32 | bit 0: the record has bounds. Every other bit is zero |
| `x`, `y` | i32, i32 | bounds origin; both 0 when bit 0 is clear |
| `width`, `height` | u32, u32 | bounds size; both 0 when bit 0 is clear |
| `state_count` | u32 | then that many u32 `node_state` values, strictly ascending, at most 64 |
| `child_count` | u32 | then that many u32 child ids, in document order |
| `property_count` | u32 | then that many properties, strictly ascending by id, at most 64: `id` u32, `len` u32, `len` bytes |

**States** a client may set: `focused` 0, `disabled` 1, `read_only` 2, and the
rest of `vitrin_view.node_state` up to `invalid_spelling` 18, plus
`in_transition` (`0x8000`) while it animates a node. Never `synthetic`
(`0x8001`), which says a node was inferred from pixels.

**Properties** a client may send, and no others:

| Property | Id | Value |
|---|---|---|
| `name` | 1 | UTF-8, at most 4096 bytes, no NUL |
| `description` | 2 | UTF-8, at most 4096 bytes, no NUL |
| `value` | 3 | UTF-8, at most 4096 bytes, no NUL |
| `source_key` | `0x8001` | 1 to 255 opaque bytes: your own name for the node's object, the same for as long as the object lives, and unique in the payload |
| `position_in_set` | 4 | u32: a row's place in its list, from 0 *(version 2)* |
| `size_of_set` | 5 | u32: how many rows a `list`, `list_box` or `tree` has, drawn or not *(version 2)* |
| `row_count` | 6 | u32: the same for a `table`, `grid` or `tree_grid` *(version 2)* |
| `children_omitted` | `0x8002` | u32, never 0: how many of the node's children you left out of the tree *(version 2)* |

A text over 4096 bytes goes in `text_run` children instead of a `value`, as
[page 12](12-semantic-nodes.md#a-text-over-4096-bytes) says: the core then
compares all of it when an agent types into the node.

**The tree.** Every record is reachable from `root` through child lists, each
record is the child of at most one record, and there is no cycle. At most
65 536 records and 16 MiB in all.

### The reference tree

The cases in §3 change one thing each in this tree, **B**: a window (id 1,
`window`, bounds 0, 0, 400 × 300, `name` "Form", `source_key` "a") whose one
child is a button (id 2, `button`, bounds 10, 20, 80 × 30, `name` "OK",
`source_key` "b"). Neither has a state. Its 148 bytes:

```
56 54 52 45 01 00 00 00 02 00 00 00 01 00 00 00
41 00 00 00 01 00 00 00 85 00 00 00 01 00 00 00
00 00 00 00 00 00 00 00 90 01 00 00 2c 01 00 00
00 00 00 00 01 00 00 00 02 00 00 00 02 00 00 00
01 00 00 00 04 00 00 00 46 6f 72 6d 01 80 00 00
01 00 00 00 61 3b 00 00 00 02 00 00 00 12 00 00
00 01 00 00 00 0a 00 00 00 14 00 00 00 50 00 00
00 1e 00 00 00 00 00 00 00 00 00 00 00 02 00 00
00 01 00 00 00 02 00 00 00 4f 4b 01 80 00 00 01
00 00 00 62
```

The empty tree is the header alone:
`56 54 52 45 01 00 00 00 00 00 00 00 00 00 00 00`.

## 3. What a shim refuses

A conforming shim answers each of these with the error named, on the object
named, and relays nothing of the request. The shim checks in this order:
`format` first, before the fd is read; then `size` against the 16 MiB bound,
also before the fd is read; then the fd; then the payload. A client that keeps
§1 and §2 never meets any of them. The names are the ones the reference client
prints.

| # | Name | What the client sends | Error |
|---|---|---|---|
| 1 | `second-surface` | `get_semantic_surface` again for the same `wl_surface` | manager `surface_exists` (0) |
| 2 | `format-zero` | B, with `format` 0 | surface `invalid_format` (1) |
| 3 | `format-two` | B, with `format` 2 | surface `invalid_format` (1) |
| 4 | `fd-pipe` | B's length as `size`, and the read end of a pipe as the fd | surface `invalid_fd` (2) |
| 5 | `fd-unsealed` | B in a memfd with no seals | surface `invalid_fd` (2) |
| 6 | `fd-no-write-seal` | B in a memfd sealed `F_SEAL_SHRINK \| F_SEAL_GROW` only | surface `invalid_fd` (2) |
| 7 | `fd-short` | B, with `size` one more than its length | surface `invalid_fd` (2) |
| 8 | `magic` | B, with `magic` `VTRX` | surface `invalid_tree` (3) |
| 9 | `header-format` | B, with the header's `format` 2 | surface `invalid_tree` (3) |
| 10 | `over-16mib` | B followed by zero bytes up to 16 MiB + 1 in all, every byte written and sealed, `size` counting them all | surface `invalid_tree` (3) |
| 11 | `trailing-byte` | B and one more zero byte, counted in `size` | surface `invalid_tree` (3) |
| 12 | `truncated` | B less its last byte | surface `invalid_tree` (3) |
| 13 | `empty-with-root` | a header with `node_count` 0 and `root` 1 | surface `invalid_tree` (3) |
| 14 | `root-unknown` | B, with `root` 3 | surface `invalid_tree` (3) |
| 15 | `ids-descending` | B's two records in the order id 2, id 1 | surface `invalid_tree` (3) |
| 16 | `cycle` | B, with the button's children `[1]` | surface `invalid_tree` (3) |
| 17 | `unreachable` | B, with the window's children `[]` | surface `invalid_tree` (3) |
| 18 | `child-unknown` | B, with the window's children `[3]` | surface `invalid_tree` (3) |
| 19 | `states-descending` | B, with the button's states `[1, 0]` | surface `invalid_tree` (3) |
| 20 | `state-unknown` | B, with the button's states `[19]` | surface `invalid_tree` (3) |
| 21 | `role-unknown` | B, with the button's role 182 | surface `invalid_tree` (3) |
| 22 | `name-not-utf8` | B, with the button's `name` the one byte `ff` | surface `invalid_tree` (3) |
| 23 | `name-too-long` | B, with the button's `name` 4097 bytes of `a` | surface `invalid_tree` (3) |
| 24 | `property-unknown` | B, with a property id 4 of one zero byte on the button, between `name` and `source_key` | surface `invalid_tree` (3) |
| 25 | `confidence` | B, with `confidence` (`0x8000`, one zero byte) on the button, between `name` and `source_key` | surface `invalid_tree` (3) |
| 26 | `key-duplicate` | B, with the button's `source_key` "a" | surface `invalid_tree` (3) |
| 27 | `synthetic` | B, with the button's states `[0x8001]` | surface `invalid_tree` (3) |

A `set_rows` meets the same errors, in the same order, once its serial has been
checked. Its cases, on an object of version 2 that was asked for `count` 3 rows
from `first` 5 of the list whose `source_key` is "list":

| # | Name | What the client sends | Error |
|---|---|---|---|
| 28 | `rows-unasked` | a good answer, with a serial it was never sent | surface `invalid_serial` (4) |
| 29 | `rows-twice` | the good answer, twice | surface `invalid_serial` (4) |
| 30 | `rows-bounds` | the good answer, with bounds on one row | surface `invalid_tree` (3) |
| 31 | `rows-too-many` | rows 5 to 8, one more than `count` | surface `invalid_tree` (3) |
| 32 | `rows-gap` | rows 5 and 7 | surface `invalid_tree` (3) |
| 33 | `rows-wrong-root` | the good answer, with the root's `source_key` "other" | surface `invalid_tree` (3) |
| 34 | `rows-not-a-row` | the good answer, with a `button` for a row | surface `invalid_tree` (3) |
| 35 | `rows-over-16mib` | the good answer and zero bytes up to 16 MiB + 1 in all | surface `invalid_tree` (3) |

"Manager" is `vitrin_semantic_manager_v1` and "surface" is
`vitrin_semantic_surface_v1`. Cases 24 to 27 are page 15's three rules of this
protocol's own; the rest are the payload page's.

One error of the XML has no case here: `no_surface` (0), which `set_tree` meets
once its `wl_surface` has been destroyed (page 15's error table). The reference
shim raises it, but no test exercises it yet: `native_tree.sh` counts its cases
against the refusals the shim's ledger records, and the shim does not ledger
this one.

## 4. What a client can count on

- **At most one relay per changed tree.** A tree set with a commit reaches the
  core at most once, as `push_tree`, beside the frame that carries that
  commit's pixels, or on a frame of its own if the commit carried no new
  pixels. A tree that a later commit overtakes before that frame is not
  relayed at all (§5, question 4). The same bytes set again are not relayed
  again.
- **The bytes are relayed unchanged** by the reference shim, whose layout makes
  window coordinates and the core's buffer coordinates equal.
- **A window that is not in front is not described upstream.** Only the front
  toplevel's tree reaches the core: the most recently mapped `xdg_toplevel`
  that is still mapped. A tree set on any other surface is held.
- **Nothing else changes.** No epoch reaches the app, and the tree grants the
  app nothing.

## 5. What writing the reference client settled

Writing `native_tree_minimal.c` from this page and the XML left these
questions, and each is answered here or on page 15 now:

1. **In what order does a shim check `set_tree`?** Page 15 said only that
   `format` comes before the fd is read. A payload over 16 MiB in an fd shorter
   than its `size` breaks two rules, so the order decides the error. Page 15
   now states the reference shim's order: `format`, the size bound, the fd,
   then the payload. Case 10 still writes every byte, so it does not depend on
   that order.
2. **Must the surface be a mapped toplevel before `set_tree` is checked?** No.
   The shim checks the request when it receives it, on any `wl_surface`. A
   client can be refused before its window maps.
3. **What does a client send to stop describing a window?** Nothing but
   `destroy` and a commit; there is no "empty tree" request. The shim produces
   the empty tree itself, and §2 gives its 16 bytes so a client can recognize
   it upstream.
4. **Does every tree a client sets reach the core?** No, and this page's first
   draft said it did ("reaches the core once"). The XML promises *at most* one
   relay per commit, and the reference shim stages one tree for its next
   upstream frame: a tree staged later replaces it
   (`vitrin_upstream_stage_tree` in `shim/src/upstream.c`). Measured: the
   reference client with its frame-callback wait removed commits its seven
   steps back to back, and the core reads 2 of its 5 changed trees, t2 and the
   empty tree; t0, t1 and the 65,536-node chain are overtaken. §1 step 4 and
   §4 now say so, and page 15's "At most once per commit" states the
   consequence.

## License

This page is prose describing `protocol/vitrin-semantic-v1.xml` (Apache-2.0)
and is licensed under [CC BY 4.0](../../LICENSE-CC-BY-4.0), per decision
D-005, like every page under `docs/protocol/`. See the repository root
[`NOTICE`](../../NOTICE) for the full license split.
