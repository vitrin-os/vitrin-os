<!-- SPDX-License-Identifier: Apache-2.0 -->
# native-demo: an egui app that describes itself

P2.5.4 ([plan 02](../../docs/plan/02-phase-2-semantic-epochs.md), E2.5). A
form with three text fields (Name, Email, City) and a Submit button, written
with [egui](https://github.com/emilk/egui). It runs as a plain Wayland client
of its shim, and beside every buffer it commits it sets the window's semantic
tree through the shim's `vitrin_semantic_manager_v1` global
([`protocol/vitrin-semantic-v1.xml`](../../protocol/vitrin-semantic-v1.xml),
[page 15](../../docs/protocol/15-vitrin-semantic-v1.md)). No accessibility bus
is involved, and the app holds no core socket.

```sh
cargo xtask native-demo        # build, run under a bare vitrin-shim, check
```

That needs a built shim (`shim/build/vitrin-shim`, or `VITRIN_C_SHIM_BIN`).
With `--no-upstream` the shim talks to no core: it is the app's only
counterpart, and its ledger is the only account of what the app sent.
★P2.5.5's gate runs the same binary under the shipped `vitrind`.

With `--rows N` the window shows a list of N contacts instead of the form
([below](#the-list-and-the-rows-it-has-not-drawn)).

## What the tree is

egui keeps an AccessKit tree of every widget it draws, and hands over the
whole tree after every pass. [`src/tree.rs`](src/tree.rs) turns that tree into
the [`canonical_v1` payload](../../docs/protocol/12-semantic-nodes.md#the-payload-canonical_v1)
and encodes it with `vitrin-protocol`'s writer. Each choice it makes is
explained there. In short:

- ids are `1..=n` in pre-order from the root, so they depend only on the
  tree's shape;
- `source_key` is the AccessKit `NodeId` (egui's widget id hash), the
  "same object" evidence page 15 asks for;
- names are computed the way an AccessKit consumer computes them, because
  egui names a text field only by `labelled_by`, and stores a label's text
  as its `value`.

**Checked at task start, as P2.5.4 requires:** egui 0.35.0 is the newest
egui that builds on the pinned toolchain (1.94.1; egui 0.36 needs 1.95). It
is built on **AccessKit 0.24.1**. The repository's schema pin is **0.25.2**
(`protocol/accesskit-map.txt`). Page 12 makes `node_role` AccessKit's `Role`,
one to one, by name, so the conversion matches roles by variant name. A
0.24 role that 0.25.2 no longer has would become `unknown`, never a different
role. For the four controls, egui's
`Response::fill_accesskit_node_from_widget_info` gives `TextInput` for a
`TextEdit`, `Button` for a `Button`, and `Label` for the field labels, under
a `Window` root. The unit test `the_four_controls_roles_are_in_the_pinned_vocabulary`
holds all four.

## What `cargo xtask native-demo` checks

The app runs with `--repaints 100`. It commits one frame, then 100 more with
nothing changed, setting its tree on every commit. Then it exits. The check
([`crates/xtask/src/native_demo.rs`](../../crates/xtask/src/native_demo.rs))
holds two accounts of the run to each other:

| The app's stdout | The shim's ledger |
|---|---|
| `CONTROLS ok=yes`: its first tree, read back with the strict reader, has exactly one `text_input` each named Name, Email and City, and one `button` named Submit | exactly one relayed non-empty tree, with the app's digest |
| `REPAINTS n=100 changed=0 digest=D`: the 100 later trees were the first one's bytes | `semantic-summary: ... unchanged=100 ... refused=0`: the shim held all 101 trees to page 15's rules, refused none, and relayed only the first |

The digest is FNV-1a 64, which the shim computes itself from the bytes it
reads off the app's memfd, so the two columns are independent accounts.

## The list, and the rows it has not drawn

`--rows 10000` is a virtualized list, as every toolkit draws a long one: egui
builds widgets for the rows in view, some 17 of 10,000, and the wheel moves the
view. The tree has nodes for those. The list says how many rows there are
(`size_of_set`), and each row its place (`position_in_set`, from 0).

The app binds version 2 of `vitrin_semantic_manager_v1`, so it can be asked for
the others (P2.5.7,
[page 15](../../docs/protocol/15-vitrin-semantic-v1.md#rows_requested)).
[`src/list.rs`](src/list.rs) answers `rows_requested` from the data the list is
drawn from: a tree with the list as its root, the rows as its children, and no
bounds on any of them. No egui pass runs, and nothing is committed. What an app
has to get right is that a row has the same `source_key` there as on screen. Here
both are the row's egui id, which is made of its place alone. The form answers
every ask with the empty tree: it has no list.

`--mute` leaves every ask unanswered, for
[`test_real_native_rows.py`](../../tests/integration/test_real_native_rows.py),
which holds the core and the SDK to what they promise of such an app.

## Lines it prints

`TREE frame=N size=S nodes=K digest=HEX16` whenever the tree's bytes change,
`CONTROLS ...` once, `REPAINTS ...` with `--repaints`, and
`SUBMITTED name=... email=... city=...` when Submit is pressed (spaces in a
value are written `\s`). `--receipt PATH` writes the submission's line to
`PATH` as well. `ROWS first=F count=C sent=K` for each time it was asked for rows:
`sent=none` when it has no such list, and `sent=nothing` with `--mute`. The list
prints no `CONTROLS`.

## How it is built, and why

- **Its own Cargo workspace,** like `fuzz/`. egui's dependency graph stays out
  of the root `Cargo.lock` and out of the root `cargo deny` budget, which is
  written for the trusted core. CI builds it in the `integration` job.
- **A software renderer** ([`src/render.rs`](src/render.rs)). A realm has no
  GPU, and neither does CI, so egui's triangles are filled on the CPU and
  shown as `wl_shm` buffers. Nearest-texel sampling, no anti-aliasing beyond
  egui's own feathering: enough for a form.
- **Keyboard through libxkbcommon** ([`src/xkb.rs`](src/xkb.rs)), opened with
  `dlopen` at run time. The reference shim generates its keymap as an agent
  types, so a key means what the latest `wl_keyboard.keymap` says.
- **One font:** Liberation Sans, the copy vendored under
  `crates/vitrin-core/assets/fonts/` (OFL-1.1, listed in `NOTICE`), compiled
  into the binary. egui's default fonts are switched off.
- **No caret blink, no animation:** both repaint for nothing an agent can see.

## License

Apache-2.0, like everything under `examples/` (`NOTICE`). The binary embeds
Liberation Sans, which stays under the SIL Open Font License 1.1.
