<!-- GENERATED FILE -- DO NOT EDIT.

Produced by tests/integration/test_semantic_coverage.py, which boots each
column's app in a realm under the shipped vitrind and the real vitrin-shim and
measures the tree an agent gets. CI's semantic-coverage job regenerates this
page and diffs it, so a hand edit is a red build. Regenerate it with the
command in that module's docstring.
-->

# Semantic coverage matrix

What an agent gets from each toolkit's accessibility tree through Vitrin: the
app runs in a realm, its tree crosses the shim's private accessibility bus,
the shim normalizes and pushes it, and the core serves it to an agent's
`observe_tree`. Every cell below was measured on that path, with no mock on
any seam, and every cell is a number or `not tested` with a footnoted reason.
The apps all show the same form (a heading, a link, text fields, check boxes,
radio buttons, a combo box, buttons, a list and a disclosure), pinned as
shim/tests/toolkits/toolkits.pin and shim/tests/firefox/firefox-esr.pin say.
The last three rows are about what is not on screen: they come from a second
run of each app, with a long text in the form and two long lists beside it.

| Capability | Firefox ESR<br>140.12.0esr | Chromium<br>159.0.8154.112 | GTK 4<br>4.22.4 | Qt 6<br>6.12.1 | AccessKit (GPUI)<br>gpui 0.3.0, accesskit 0.24.1 |
|---|---|---|---|---|---|
| tree-present (nodes) | 110 | 323 | 60 | 29 | 31 |
| roles-mapped | 110/110 | 323/323 | 60/60 | 29/29 | 31/31 |
| names-present | 65/110 | 92/323 | 30/60 | 23/29 | 26/31 |
| actionable nodes | 35 | 95 | 17 | 11 | 13 |
| live-update latency | ≤ 500 ms | ≤ 500 ms | ≤ 500 ms | > 5000 ms | ≤ 500 ms |
| long text served whole | 438000/438000 | 438000/438000 | 438000/438000 | 438000/438000 | 438000/438000 |
| off-screen node revealed | 5/5, 0 by wheel | 5/5, 0 by wheel | 5/5, 5 by wheel | 5/5, 5 by wheel | 5/5, 5 by wheel |
| virtualized list read whole | 500/500 | 500/500 | 500/500 | 43/500 | 500/500 |

## What each row measures

- **tree-present (nodes)**: the node count of the app's settled tree as `observe_tree` serves it to an agent. Settled: the same node count, multiset of roles and count of named nodes in 3 observations in a row, 3.2 s apart. 0: no tree within 150 s.
- **roles-mapped**: nodes whose role is not `unknown`, over all nodes. It counts that a role was given, not that it helps: 53 of Chromium's are `alert`, empty and `hidden`, which its toolbar's icons keep to announce from.
- **names-present**: nodes with a non-empty name, over all nodes.
- **actionable nodes**: nodes whose role is one of: `button`, `check_box`, `color_well`, `combo_box`, `date_input`, `date_time_input`, `default_button`, `disclosure_triangle`, `editable_combo_box`, `email_input`, `link`, `list_box_option`, `menu_item`, `menu_item_check_box`, `menu_item_radio`, `menu_list_option`, `month_input`, `multiline_text_input`, `number_input`, `password_input`, `phone_number_input`, `radio_button`, `search_input`, `slider`, `spin_button`, `switch`, `tab`, `text_input`, `time_input`, `tree_item`, `url_input`, `week_input`.
- **live-update latency**: the app rewrites its heading to `tick <ms since the epoch>` every 500 ms. The harness polls `observe_tree` every 20 ms and, for each of the first 9 values it sees, subtracts the time written into it from the time it first saw it. The cell is the median, rounded up to the next of 500 ms, 1000 ms, 5000 ms; `> 5000 ms` when it is past the last, or when fewer than 9 values were measured within 30 s. The first value seen is not measured: it may have been written before the first poll.
- **long text served whole**: the app holds a text of 438000 bytes in a multi-line field, and an agent reads it back in the SDK's pages (`Tree.text`). The cell is the bytes read back up to the first that differs, over the bytes the app holds. What is served past the text's end is not counted.
- **off-screen node revealed**: in a list of 500 rows that are all in the tree, `Grant.reveal` is called for 5 rows, one after the other, each far out of view, with 60 s for each. The cell is the rows that came into view, over the rows asked for, and how many of those took the mouse wheel: the SDK asks the app first (`reveal_node`, AT-SPI's `ScrollTo`) and turns the wheel when the app does not do it. The wheel is counted from the flight recorder. `0 by wheel` with every row in view is an app that answers. In the Qt 6 and AccessKit apps, whose trees name no scrolling area, the list is over the middle of the window, where the SDK then turns the wheel.
- **virtualized list read whole**: of a list of 500 rows that has nodes only for the rows near the view, the rows `Grant.rows` returned with the right text at the right place, over all of them. For Qt 6 this is Qt Quick's `ListView`, in an app of its own: Qt Widgets' list, which the row above uses, has every row in its tree.

## Not tested

Every cell above was measured.
