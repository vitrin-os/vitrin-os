// SPDX-License-Identifier: MPL-2.0
/*
 * a11y_norm.h -- normalize an AT-SPI2 tree onto Vitrin's node schema and
 * serialize it as `canonical_v1` (P2.1.5, issue #327).
 *
 * WHERE THIS SITS. The collector (a11y.h, P2.1.4) keeps a live mirror of the
 * app's accessible tree in AT-SPI's own vocabulary: AtspiRole numbers, the
 * two-word AtspiStateSet, the Name, Description and Text strings. This file
 * is the other half of E2.1's normalization split: it turns that vocabulary
 * into P2.1.1's schema (docs/protocol/12-semantic-nodes.md) and writes the
 * payload `vitrin_shim_surface.push_tree` carries. The core receives bytes
 * in `canonical_v1` and nothing else: no AtspiRole, no D-Bus type and no
 * parser crosses the TCB boundary (plan risk R7).
 *
 * PURE ON PURPOSE. Nothing here touches sd-bus, wlroots or the shim's state,
 * so the same code runs inside the shim and inside the golden-fixture tool
 * (tests/a11y_normalize.c), which replays a recorded AT-SPI dump through it.
 * A golden fixture is therefore a test of the code the shim runs, not of a
 * copy of it.
 *
 * THE MAPPING, in four parts (a11y_norm.c has the tables and their
 * reasons):
 *
 *   - roles: one AtspiRole to one `node_role`. AccessKit's own AT-SPI
 *     adapter maps many of its roles onto one AT-SPI role (every landmark
 *     to `landmark`, every text input to `entry`), so the inverse cannot
 *     recover what AT-SPI never carried; each AT-SPI role maps to the
 *     AccessKit role the adapter would have produced it from, and where
 *     several would, to the most general of them. Two roles are refined by
 *     a state: `entry`/`text` with MULTI_LINE is `multiline_text_input`.
 *   - states: the AT-SPI states that name a `node_state` directly, the
 *     implied states the schema page requires (checked implies checkable,
 *     and so on), and the two that AT-SPI expresses by absence (disabled,
 *     hidden).
 *   - properties: Name to `name`, Description to `description`, and the
 *     Text interface's content to `value`. Each is valid UTF-8 of at most
 *     4096 bytes, with U+FFFC (AT-SPI's embedded-object placeholder)
 *     removed; an empty string is absent. A name or a description is cut
 *     there, at a character boundary. A text is not (P2.2.9): a longer one is
 *     carried whole as `text_run` children, cut where a11y_runs.h keeps the
 *     cuts, and the node has no `value`.
 *     And `source_key` (P2.2.1): the bus name, one NUL and the object
 *     path, the pair the mirror keys the node by, as opaque bytes the core
 *     only compares. It is what lets the core tell that two trees' records
 *     came from one accessible, without a word of AT-SPI reaching it.
 *
 *   - rows (P2.1.12): how many rows a list has, and which of them a row is,
 *     from what the app said of the list and of each of its rows
 *     (a11y_norm.c, "rows that are not in the tree"); and
 *     `children_omitted`, how many children of a node the collector or the
 *     payload's bounds left out.
 *
 *   - bounds: the Component interface's GetExtents in ATSPI_COORD_TYPE_WINDOW,
 *     the toplevel window's own coordinates. The shim's one layout rule
 *     (xdg.c) is a single maximized toplevel at the origin, with no
 *     decorations and an output scale of 1, so for a toolkit whose window
 *     origin is its surface's origin they are the surface's buffer
 *     coordinates, the space the schema page names. A node without the
 *     Component interface, whose app could not answer GetExtents, or whose
 *     width or height is negative (AT-SPI's "no extents") has no bounds:
 *     `record_flags` bit 0 is clear. The translation from buffer to realm
 *     view coordinates is the core's (12-semantic-nodes.md), never the
 *     shim's: the shim does not know where the core places the surface.
 */
#ifndef VITRIN_A11Y_NORM_H
#define VITRIN_A11Y_NORM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "a11y_runs.h"

/* The payload's bounds (docs/protocol/12-semantic-nodes.md). */
#define VITRIN_TREE_MAX_BYTES (16u * 1024u * 1024u)
#define VITRIN_TREE_MAX_NODES 65536u
#define VITRIN_TREE_MAX_STATES 64u
#define VITRIN_TREE_MAX_STRING 4096u
#define VITRIN_TREE_HEADER_LEN 16u
/* The longest `source_key` (docs/protocol/12-semantic-nodes.md, "The source
 * key"); a node whose key would be longer is sent without one. */
#define VITRIN_TREE_MAX_SOURCE_KEY 255u

/* One node as AT-SPI reported it: the raw values the mirror holds. */
struct vitrin_atspi_node {
	uint32_t role;        /* an AtspiRole value */
	uint32_t states[2];   /* the AtspiStateSet, as GetState returns it */
	const char *name;     /* NULL or "" when the node has none */
	const char *desc;
	const char *text;     /* NULL when the node has no Text interface */
	/* The runs of `text`, up to date with it (vitrin_text_runs_update). NULL
	 * only for a text known to fit a `value`: a longer one is cut to it. */
	const struct vitrin_text_runs *runs;
	bool has_extents;     /* GetExtents answered (the node implements Component) */
	int32_t extents[4];   /* x, y, width, height in window coordinates */
	/* The collector's own reading, not the app's: the node moved between two
	 * reads while the app drew (a11y.h, IN TRANSITION). Carried as the
	 * `in_transition` state, and only on a node with extents. */
	bool in_transition;
	/* What the app said of the rows of a list, on a node that is one or a row
	 * of one (vitrin_a11y_is_list, _is_row); 0 where it said nothing. */
	uint32_t pos_in_set; /* the attribute `posinset`, counted from 1 */
	uint32_t set_size;   /* `setsize` */
	uint32_t item_count; /* `child-item-count` */
	uint32_t n_rows;     /* the Table interface's NRows */
	/* An element of a web page, or a node that would not say. A browser whose
	 * page declares no total answers with the number of elements there are. */
	bool markup;
	/* A node of AtspiRole `alert` whose page declares it ARIA's `alert`
	 * (vitrin_a11y_says_alert); false where nothing said so. */
	bool says_alert;
	uint32_t omitted;     /* children of the app's that `kids` does not have */
	const uint32_t *kids; /* indices into the same array */
	size_t n_kids;
	/* The accessible's key in the mirror, which the node's `source_key` is
	 * made from: bus name, one NUL, object path. Both NULL for a node with
	 * no source (the synthetic `application` root). */
	const char *bus, *path;
};

/* One node in the schema's terms, ready to encode. Strings are counted,
 * already valid UTF-8 within VITRIN_TREE_MAX_STRING; NULL means absent. */
struct vitrin_tree_node {
	uint32_t id;
	uint32_t role; /* a node_role value */
	bool has_bounds;
	int32_t x, y;
	uint32_t width, height;
	const uint32_t *states; /* strictly ascending */
	size_t n_states;
	const uint32_t *kids; /* child ids, in document order */
	size_t n_kids;
	const char *name, *description, *value;
	size_t name_len, description_len, value_len;
	bool has_position;
	uint32_t position_in_set;                          /* counted from 0 */
	uint32_t size_of_set, row_count, children_omitted; /* 0 means absent */
	const uint8_t *source_key; /* opaque; NULL means absent */
	size_t source_key_len;
};

/* A growable output buffer. `failed` latches on allocation failure. */
struct vitrin_tree_buf {
	uint8_t *data;
	size_t len, cap;
	bool failed;
};

/* The encoder, for nodes already in the schema's terms. The caller writes
 * the header, then exactly `node_count` records in strictly ascending id.
 * It checks nothing about the tree's shape: that is the caller's to hold. */
void vitrin_tree_begin(struct vitrin_tree_buf *b, uint32_t node_count, uint32_t root);
void vitrin_tree_put(struct vitrin_tree_buf *b, const struct vitrin_tree_node *n);
/* Bytes `vitrin_tree_put` appends for `n`, its record_len field included. */
size_t vitrin_tree_record_size(const struct vitrin_tree_node *n);

/* A `source_key` as the core names a node by it: lowercase hex, two digits a
 * byte. Writes the key and returns its length, or 0 for a string that spells
 * none: an odd or empty one, one too long, another character. */
size_t vitrin_tree_key_from_hex(const char *hex, size_t len,
	uint8_t key[VITRIN_TREE_MAX_SOURCE_KEY]);

/* The role and the states of one AT-SPI node in the schema's terms.
 * `states` receives at most VITRIN_TREE_MAX_STATES values, ascending; the
 * count is returned. */
uint32_t vitrin_a11y_map_role(uint32_t atspi_role, const uint32_t atspi_states[2],
	bool says_alert);
size_t vitrin_a11y_map_states(uint32_t atspi_role, const uint32_t atspi_states[2],
	uint32_t states[VITRIN_TREE_MAX_STATES]);

/* Whether an AtspiRole is a list, whose rows an app may give only some of, or a
 * row of one. The attributes that say how many there are are read for these
 * alone: one more read for every node is what that would cost otherwise. */
bool vitrin_a11y_is_list(uint32_t atspi_role);
bool vitrin_a11y_is_row(uint32_t atspi_role);

/* Whether an AtspiRole is `alert`, which is two things (a11y_norm.c, FIREFOX'S
 * ALERT): the attribute `xml-roles` is read for it, to tell them apart. */
bool vitrin_a11y_is_alert(uint32_t atspi_role);
/* Whether an `xml-roles`, a page's own `role` attribute, makes a node of that
 * role ARIA's `alert`: of `alert` and `alertdialog`, the one it names first. */
bool vitrin_a11y_says_alert(const char *xml_roles);

/* Copy `in` into `out` (`max` + 1 bytes) the way a property is carried:
 * U+FFFC removed, cut at the first invalid UTF-8 sequence and at `max` bytes
 * on a character boundary. Returns the length. */
size_t vitrin_a11y_clean(const char *in, char *out, size_t max);
/* The same for a property's VITRIN_TREE_MAX_STRING bytes; 0 means the
 * property is absent. */
size_t vitrin_a11y_clean_string(const char *in, char out[VITRIN_TREE_MAX_STRING + 1]);

/* Normalize and serialize a whole tree.
 *
 * `nodes` is in DEPTH-FIRST PREORDER: nodes[0] is the root, and every other
 * node appears in exactly one `kids` list, after its parent. A node's runs
 * come before its other children. Ids count the records from 1 in preorder,
 * runs included, so they ascend in record order and the encoding is the one
 * canonical encoding of this tree. `n` = 0 is the empty tree.
 *
 * The payload is held within the schema's bounds by keeping a PREORDER
 * PREFIX of the nodes: a prefix of a preorder is always a tree containing
 * the root, so cutting it costs the tail of the document and never its
 * shape. The cut is reported in `*kept`, and in the payload on every node that
 * lost a child to it (`children_omitted`). A node whose text is in runs is there
 * with the runs that hold its first 4096 bytes, what a `value` holds, or not at
 * all: the core compares what it is sent, and an edit it is sent nothing of
 * would leave an act aimed at the old text good. The runs after those get what
 * room the kept nodes leave, in document order, so a long text takes less room
 * from the elements after it than two full `value`s would. A text whose runs do
 * not all fit, like one the app's own goes on after (`runs->cut`), ends in a
 * run with no `value`, which says so.
 *
 * Returns a malloc'd payload in `*out` and its length in `*len`, or false
 * when memory ran out (nothing is returned then). */
bool vitrin_a11y_serialize(const struct vitrin_atspi_node *nodes, size_t n, uint8_t **out,
	size_t *len, size_t *kept);

#endif /* VITRIN_A11Y_NORM_H */
