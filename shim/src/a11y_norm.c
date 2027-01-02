/* a11y_norm.c -- AT-SPI2 onto Vitrin's node schema, and the canonical_v1
 * encoder (P2.1.5, issue #327). See a11y_norm.h for where this sits.
 *
 * SPDX-License-Identifier: MPL-2.0
 */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

#include "a11y_norm.h"
#include "vitrin-protocol.h"

/* ---- the encoder ---------------------------------------------------------- */

static void reserve(struct vitrin_tree_buf *b, size_t more) {
	if (b->failed || b->len + more <= b->cap) {
		return;
	}
	size_t cap = b->cap == 0 ? 4096 : b->cap;
	while (cap < b->len + more) {
		cap *= 2;
	}
	uint8_t *grown = realloc(b->data, cap);
	if (grown == NULL) {
		b->failed = true;
		return;
	}
	b->data = grown;
	b->cap = cap;
}

static void put_u32(struct vitrin_tree_buf *b, uint32_t v) {
	reserve(b, 4);
	if (b->failed) {
		return;
	}
	b->data[b->len++] = (uint8_t)v;
	b->data[b->len++] = (uint8_t)(v >> 8);
	b->data[b->len++] = (uint8_t)(v >> 16);
	b->data[b->len++] = (uint8_t)(v >> 24);
}

static void put_bytes(struct vitrin_tree_buf *b, const void *p, size_t n) {
	reserve(b, n);
	if (b->failed || n == 0) {
		return;
	}
	memcpy(b->data + b->len, p, n);
	b->len += n;
}

void vitrin_tree_begin(struct vitrin_tree_buf *b, uint32_t node_count, uint32_t root) {
	put_bytes(b, "VTRE", 4);
	put_u32(b, VITRIN_VIEW_TREE_FORMAT_CANONICAL_V1);
	put_u32(b, node_count);
	put_u32(b, root);
}

static int hex_digit(char c) {
	return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

size_t vitrin_tree_key_from_hex(const char *hex, size_t len,
		uint8_t key[VITRIN_TREE_MAX_SOURCE_KEY]) {
	size_t n = len / 2;
	if (len % 2 != 0 || n > VITRIN_TREE_MAX_SOURCE_KEY) {
		return 0;
	}
	for (size_t i = 0; i < n; i++) {
		int hi = hex_digit(hex[2 * i]), lo = hex_digit(hex[2 * i + 1]);
		if (hi < 0 || lo < 0) {
			return 0;
		}
		key[i] = (uint8_t)(hi << 4 | lo);
	}
	return n;
}

/* A u32 property: its id, its length and its value. */
#define COUNT_PROP_SIZE 12u

static size_t n_counts(const struct vitrin_tree_node *n) {
	return (size_t)n->has_position + (n->size_of_set > 0) + (n->row_count > 0) +
	       (n->children_omitted > 0);
}

static size_t n_props(const struct vitrin_tree_node *n) {
	return (n->name != NULL) + (n->description != NULL) + (n->value != NULL) + n_counts(n) +
	       (n->source_key != NULL);
}

size_t vitrin_tree_record_size(const struct vitrin_tree_node *n) {
	size_t size = 4 /* record_len */ + 4 * 4 /* id role flags x */ + 4 * 3 /* y w h */ +
		      4 + 4 * n->n_states + 4 + 4 * n->n_kids + 4 + 8 * n_props(n);
	size += n->name != NULL ? n->name_len : 0;
	size += n->description != NULL ? n->description_len : 0;
	size += n->value != NULL ? n->value_len : 0;
	size += n->source_key != NULL ? n->source_key_len : 0;
	size += (COUNT_PROP_SIZE - 8) * n_counts(n);
	return size;
}

static void put_prop(struct vitrin_tree_buf *b, uint32_t id, const char *v, size_t len) {
	if (v == NULL) {
		return;
	}
	put_u32(b, id);
	put_u32(b, (uint32_t)len);
	put_bytes(b, v, len);
}

static void put_count(struct vitrin_tree_buf *b, uint32_t id, bool there, uint32_t v) {
	if (there) {
		put_u32(b, id);
		put_u32(b, 4);
		put_u32(b, v);
	}
}

void vitrin_tree_put(struct vitrin_tree_buf *b, const struct vitrin_tree_node *n) {
	put_u32(b, (uint32_t)(vitrin_tree_record_size(n) - 4));
	put_u32(b, n->id);
	put_u32(b, n->role);
	put_u32(b, n->has_bounds ? 1u : 0u);
	put_u32(b, n->has_bounds ? (uint32_t)n->x : 0u);
	put_u32(b, n->has_bounds ? (uint32_t)n->y : 0u);
	put_u32(b, n->has_bounds ? n->width : 0u);
	put_u32(b, n->has_bounds ? n->height : 0u);
	put_u32(b, (uint32_t)n->n_states);
	for (size_t i = 0; i < n->n_states; i++) {
		put_u32(b, n->states[i]);
	}
	put_u32(b, (uint32_t)n->n_kids);
	for (size_t i = 0; i < n->n_kids; i++) {
		put_u32(b, n->kids[i]);
	}
	/* Strictly ascending property id: name (1), description (2), value (3),
	 * position_in_set (4), size_of_set (5), row_count (6), source_key (0x8001),
	 * children_omitted (0x8002). */
	put_u32(b, (uint32_t)n_props(n));
	put_prop(b, VITRIN_VIEW_NODE_PROPERTY_NAME, n->name, n->name_len);
	put_prop(b, VITRIN_VIEW_NODE_PROPERTY_DESCRIPTION, n->description, n->description_len);
	put_prop(b, VITRIN_VIEW_NODE_PROPERTY_VALUE, n->value, n->value_len);
	put_count(b, VITRIN_VIEW_NODE_PROPERTY_POSITION_IN_SET, n->has_position,
		n->position_in_set);
	put_count(b, VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET, n->size_of_set > 0, n->size_of_set);
	put_count(b, VITRIN_VIEW_NODE_PROPERTY_ROW_COUNT, n->row_count > 0, n->row_count);
	put_prop(b, VITRIN_VIEW_NODE_PROPERTY_SOURCE_KEY, (const char *)n->source_key,
		n->source_key_len);
	put_count(b, VITRIN_VIEW_NODE_PROPERTY_CHILDREN_OMITTED, n->children_omitted > 0,
		n->children_omitted);
}

/* ---- roles ----------------------------------------------------------------- */

/* AtspiRole (at-spi2-core's atspi-constants.h; the values are AT-SPI's wire
 * values and have never moved) to node_role.
 *
 * HOW EACH LINE WAS CHOSEN. AccessKit's AT-SPI adapter
 * (accesskit_atspi_common, the one AccessKit 0.25 ships with) maps
 * AccessKit roles onto AT-SPI roles, many to one. This table is that map
 * read backwards: each AT-SPI role goes to the AccessKit role the adapter
 * produces it from, and where several produce it, to the most general one
 * (`panel` comes from Group, Pane, ScrollView, Figure, RadioGroup and five
 * more; it is `group`). An AT-SPI role the adapter never produces goes to
 * the role that names the same thing (`calendar` is a `grid` of days,
 * `separator` is ARIA's separator, which AccessKit calls `splitter`), and
 * to `unknown` when nothing does. What the adapter collapsed, this cannot
 * split again: an AT-SPI `landmark` is a `region`, whichever landmark it
 * was.
 *
 * CHROMIUM'S MANY ALERTS are its own. It sends ARIA's alert as `notification`
 * and alertdialog as `alert`, as the adapter does, and the table reads both
 * right. But each icon of its toolbar also holds an empty `notification`, there
 * to be announced from: 53 of the 323 nodes of a page with no alert in it
 * (159.0.8154.112, 2026-12-31). All 53 are hidden, by AT-SPI's states and so
 * by node_state, and have no name, so a search for an alert that wants one on
 * screen leaves out `hidden`.
 *
 * FIREFOX'S ALERT is the other way round: it sends ARIA's alert as `alert`
 * (140 ESR, 2026-12-31), the value that is an alertdialog from Chromium and
 * from the adapter. The number cannot tell them apart, so what the page wrote
 * does: a node of that role whose `xml-roles` names an alert is an `alert`, and
 * any other stays an `alert_dialog`. Firefox's first answer for a new alert may
 * lack the attribute, with no signal when it comes (2027-01-02): the late re-read
 * (a11y.h) finds it, and until then the node is an `alert_dialog`. */
static const uint32_t role_map[] = {
	[0] = VITRIN_VIEW_NODE_ROLE_UNKNOWN, /* invalid */
	[1] = VITRIN_VIEW_NODE_ROLE_LABEL, /* accelerator_label */
	[2] = VITRIN_VIEW_NODE_ROLE_ALERT_DIALOG, /* alert */
	[3] = VITRIN_VIEW_NODE_ROLE_IMAGE, /* animation */
	[4] = VITRIN_VIEW_NODE_ROLE_IMAGE, /* arrow */
	[5] = VITRIN_VIEW_NODE_ROLE_GRID, /* calendar */
	[6] = VITRIN_VIEW_NODE_ROLE_CANVAS, /* canvas */
	[7] = VITRIN_VIEW_NODE_ROLE_CHECK_BOX, /* check_box */
	[8] = VITRIN_VIEW_NODE_ROLE_MENU_ITEM_CHECK_BOX, /* check_menu_item */
	[9] = VITRIN_VIEW_NODE_ROLE_COLOR_WELL, /* color_chooser */
	[10] = VITRIN_VIEW_NODE_ROLE_COLUMN_HEADER, /* column_header */
	[11] = VITRIN_VIEW_NODE_ROLE_COMBO_BOX, /* combo_box */
	[12] = VITRIN_VIEW_NODE_ROLE_DATE_INPUT, /* date_editor */
	[13] = VITRIN_VIEW_NODE_ROLE_IMAGE, /* desktop_icon */
	[14] = VITRIN_VIEW_NODE_ROLE_PANE, /* desktop_frame */
	[15] = VITRIN_VIEW_NODE_ROLE_SLIDER, /* dial */
	[16] = VITRIN_VIEW_NODE_ROLE_DIALOG, /* dialog */
	[17] = VITRIN_VIEW_NODE_ROLE_PANE, /* directory_pane */
	[18] = VITRIN_VIEW_NODE_ROLE_CANVAS, /* drawing_area */
	[19] = VITRIN_VIEW_NODE_ROLE_PANE, /* file_chooser */
	[20] = VITRIN_VIEW_NODE_ROLE_GENERIC_CONTAINER, /* filler */
	[21] = VITRIN_VIEW_NODE_ROLE_GENERIC_CONTAINER, /* focus_traversable */
	[22] = VITRIN_VIEW_NODE_ROLE_PANE, /* font_chooser */
	[23] = VITRIN_VIEW_NODE_ROLE_WINDOW, /* frame */
	[24] = VITRIN_VIEW_NODE_ROLE_PANE, /* glass_pane */
	[25] = VITRIN_VIEW_NODE_ROLE_GENERIC_CONTAINER, /* html_container */
	[26] = VITRIN_VIEW_NODE_ROLE_IMAGE, /* icon */
	[27] = VITRIN_VIEW_NODE_ROLE_IMAGE, /* image */
	[28] = VITRIN_VIEW_NODE_ROLE_IFRAME, /* internal_frame */
	[29] = VITRIN_VIEW_NODE_ROLE_LABEL, /* label */
	[30] = VITRIN_VIEW_NODE_ROLE_PANE, /* layered_pane */
	[31] = VITRIN_VIEW_NODE_ROLE_LIST, /* list */
	[32] = VITRIN_VIEW_NODE_ROLE_LIST_ITEM, /* list_item */
	[33] = VITRIN_VIEW_NODE_ROLE_MENU, /* menu */
	[34] = VITRIN_VIEW_NODE_ROLE_MENU_BAR, /* menu_bar */
	[35] = VITRIN_VIEW_NODE_ROLE_MENU_ITEM, /* menu_item */
	[36] = VITRIN_VIEW_NODE_ROLE_PANE, /* option_pane */
	[37] = VITRIN_VIEW_NODE_ROLE_TAB, /* page_tab */
	[38] = VITRIN_VIEW_NODE_ROLE_TAB_LIST, /* page_tab_list */
	[39] = VITRIN_VIEW_NODE_ROLE_GROUP, /* panel */
	[40] = VITRIN_VIEW_NODE_ROLE_PASSWORD_INPUT, /* password_text */
	[41] = VITRIN_VIEW_NODE_ROLE_MENU, /* popup_menu */
	[42] = VITRIN_VIEW_NODE_ROLE_PROGRESS_INDICATOR, /* progress_bar */
	[43] = VITRIN_VIEW_NODE_ROLE_BUTTON, /* button */
	[44] = VITRIN_VIEW_NODE_ROLE_RADIO_BUTTON, /* radio_button */
	[45] = VITRIN_VIEW_NODE_ROLE_MENU_ITEM_RADIO, /* radio_menu_item */
	[46] = VITRIN_VIEW_NODE_ROLE_PANE, /* root_pane */
	[47] = VITRIN_VIEW_NODE_ROLE_ROW_HEADER, /* row_header */
	[48] = VITRIN_VIEW_NODE_ROLE_SCROLL_BAR, /* scroll_bar */
	[49] = VITRIN_VIEW_NODE_ROLE_SCROLL_VIEW, /* scroll_pane */
	[50] = VITRIN_VIEW_NODE_ROLE_SPLITTER, /* separator */
	[51] = VITRIN_VIEW_NODE_ROLE_SLIDER, /* slider */
	[52] = VITRIN_VIEW_NODE_ROLE_SPIN_BUTTON, /* spin_button */
	[53] = VITRIN_VIEW_NODE_ROLE_PANE, /* split_pane */
	[54] = VITRIN_VIEW_NODE_ROLE_STATUS, /* status_bar */
	[55] = VITRIN_VIEW_NODE_ROLE_TABLE, /* table */
	[56] = VITRIN_VIEW_NODE_ROLE_CELL, /* table_cell */
	[57] = VITRIN_VIEW_NODE_ROLE_COLUMN_HEADER, /* table_column_header */
	[58] = VITRIN_VIEW_NODE_ROLE_ROW_HEADER, /* table_row_header */
	[59] = VITRIN_VIEW_NODE_ROLE_MENU_ITEM, /* tearoff_menu_item */
	[60] = VITRIN_VIEW_NODE_ROLE_TERMINAL, /* terminal */
	[61] = VITRIN_VIEW_NODE_ROLE_TEXT_INPUT, /* text */
	[62] = VITRIN_VIEW_NODE_ROLE_BUTTON, /* toggle_button */
	[63] = VITRIN_VIEW_NODE_ROLE_TOOLBAR, /* tool_bar */
	[64] = VITRIN_VIEW_NODE_ROLE_TOOLTIP, /* tool_tip */
	[65] = VITRIN_VIEW_NODE_ROLE_TREE, /* tree */
	[66] = VITRIN_VIEW_NODE_ROLE_TREE_GRID, /* tree_table */
	[67] = VITRIN_VIEW_NODE_ROLE_UNKNOWN, /* unknown */
	[68] = VITRIN_VIEW_NODE_ROLE_SCROLL_VIEW, /* viewport */
	[69] = VITRIN_VIEW_NODE_ROLE_WINDOW, /* window */
	[70] = VITRIN_VIEW_NODE_ROLE_UNKNOWN, /* extended */
	[71] = VITRIN_VIEW_NODE_ROLE_SECTION_HEADER, /* header */
	[72] = VITRIN_VIEW_NODE_ROLE_SECTION_FOOTER, /* footer */
	[73] = VITRIN_VIEW_NODE_ROLE_PARAGRAPH, /* paragraph */
	[74] = VITRIN_VIEW_NODE_ROLE_UNKNOWN, /* ruler */
	[75] = VITRIN_VIEW_NODE_ROLE_APPLICATION, /* application */
	[76] = VITRIN_VIEW_NODE_ROLE_COMBO_BOX, /* autocomplete */
	[77] = VITRIN_VIEW_NODE_ROLE_TEXT_INPUT, /* editbar */
	[78] = VITRIN_VIEW_NODE_ROLE_EMBEDDED_OBJECT, /* embedded */
	[79] = VITRIN_VIEW_NODE_ROLE_TEXT_INPUT, /* entry */
	[80] = VITRIN_VIEW_NODE_ROLE_FIGURE, /* chart */
	[81] = VITRIN_VIEW_NODE_ROLE_CAPTION, /* caption */
	[82] = VITRIN_VIEW_NODE_ROLE_DOCUMENT, /* document_frame */
	[83] = VITRIN_VIEW_NODE_ROLE_HEADING, /* heading */
	[84] = VITRIN_VIEW_NODE_ROLE_SECTION, /* page */
	[85] = VITRIN_VIEW_NODE_ROLE_SECTION, /* section */
	[86] = VITRIN_VIEW_NODE_ROLE_UNKNOWN, /* redundant_object */
	[87] = VITRIN_VIEW_NODE_ROLE_FORM, /* form */
	[88] = VITRIN_VIEW_NODE_ROLE_LINK, /* link */
	[89] = VITRIN_VIEW_NODE_ROLE_WINDOW, /* input_method_window */
	[90] = VITRIN_VIEW_NODE_ROLE_ROW, /* table_row */
	[91] = VITRIN_VIEW_NODE_ROLE_TREE_ITEM, /* tree_item */
	[92] = VITRIN_VIEW_NODE_ROLE_DOCUMENT, /* document_spreadsheet */
	[93] = VITRIN_VIEW_NODE_ROLE_DOCUMENT, /* document_presentation */
	[94] = VITRIN_VIEW_NODE_ROLE_DOCUMENT, /* document_text */
	[95] = VITRIN_VIEW_NODE_ROLE_ROOT_WEB_AREA, /* document_web */
	[96] = VITRIN_VIEW_NODE_ROLE_DOCUMENT, /* document_email */
	[97] = VITRIN_VIEW_NODE_ROLE_COMMENT, /* comment */
	[98] = VITRIN_VIEW_NODE_ROLE_LIST_BOX, /* list_box */
	[99] = VITRIN_VIEW_NODE_ROLE_GROUP, /* grouping */
	[100] = VITRIN_VIEW_NODE_ROLE_IMAGE, /* image_map */
	[101] = VITRIN_VIEW_NODE_ROLE_ALERT, /* notification */
	[102] = VITRIN_VIEW_NODE_ROLE_STATUS, /* info_bar */
	[103] = VITRIN_VIEW_NODE_ROLE_METER, /* level_bar */
	[104] = VITRIN_VIEW_NODE_ROLE_TITLE_BAR, /* title_bar */
	[105] = VITRIN_VIEW_NODE_ROLE_BLOCKQUOTE, /* block_quote */
	[106] = VITRIN_VIEW_NODE_ROLE_AUDIO, /* audio */
	[107] = VITRIN_VIEW_NODE_ROLE_VIDEO, /* video */
	[108] = VITRIN_VIEW_NODE_ROLE_DEFINITION, /* definition */
	[109] = VITRIN_VIEW_NODE_ROLE_ARTICLE, /* article */
	[110] = VITRIN_VIEW_NODE_ROLE_REGION, /* landmark */
	[111] = VITRIN_VIEW_NODE_ROLE_LOG, /* log */
	[112] = VITRIN_VIEW_NODE_ROLE_MARQUEE, /* marquee */
	[113] = VITRIN_VIEW_NODE_ROLE_MATH, /* math */
	[114] = VITRIN_VIEW_NODE_ROLE_SLIDER, /* rating */
	[115] = VITRIN_VIEW_NODE_ROLE_TIMER, /* timer */
	[116] = VITRIN_VIEW_NODE_ROLE_TEXT_RUN, /* static */
	[117] = VITRIN_VIEW_NODE_ROLE_MATH, /* math_fraction */
	[118] = VITRIN_VIEW_NODE_ROLE_MATH, /* math_root */
	[119] = VITRIN_VIEW_NODE_ROLE_GENERIC_CONTAINER, /* subscript */
	[120] = VITRIN_VIEW_NODE_ROLE_GENERIC_CONTAINER, /* superscript */
	[121] = VITRIN_VIEW_NODE_ROLE_DESCRIPTION_LIST, /* description_list */
	[122] = VITRIN_VIEW_NODE_ROLE_TERM, /* description_term */
	[123] = VITRIN_VIEW_NODE_ROLE_DEFINITION, /* description_value */
	[124] = VITRIN_VIEW_NODE_ROLE_DOC_FOOTNOTE, /* footnote */
	[125] = VITRIN_VIEW_NODE_ROLE_CONTENT_DELETION, /* content_deletion */
	[126] = VITRIN_VIEW_NODE_ROLE_CONTENT_INSERTION, /* content_insertion */
	[127] = VITRIN_VIEW_NODE_ROLE_MARK, /* mark */
	[128] = VITRIN_VIEW_NODE_ROLE_SUGGESTION, /* suggestion */
	[129] = VITRIN_VIEW_NODE_ROLE_BUTTON, /* push_button_menu */
	[130] = VITRIN_VIEW_NODE_ROLE_SWITCH, /* switch */
};

/* AtspiStateType bit indices (the same table a11y.c spells by name). */
enum {
	S_BUSY = 3,
	S_CHECKED = 4,
	S_ENABLED = 8,
	S_EXPANDABLE = 9,
	S_EXPANDED = 10,
	S_FOCUSED = 12,
	S_MODAL = 16,
	S_MULTI_LINE = 17,
	S_MULTISELECTABLE = 18,
	S_PRESSED = 20,
	S_SELECTABLE = 22,
	S_SELECTED = 23,
	S_SENSITIVE = 24,
	S_VISIBLE = 30,
	S_INDETERMINATE = 32,
	S_REQUIRED = 33,
	S_INVALID_ENTRY = 36,
	S_VISITED = 40,
	S_CHECKABLE = 41,
	S_READ_ONLY = 43,
};

/* AtspiRole values this file refines by role. */
enum {
	R_ALERT = 2,
	R_APPLICATION = 75,
	R_CHECK_BOX = 7,
	R_CHECK_MENU_ITEM = 8,
	R_ENTRY = 79,
	R_LIST = 31,
	R_LIST_BOX = 98,
	R_LIST_ITEM = 32,
	R_RADIO_BUTTON = 44,
	R_RADIO_MENU_ITEM = 45,
	R_SWITCH = 130,
	R_TABLE = 55,
	R_TABLE_ROW = 90,
	R_TEXT = 61,
	R_TOGGLE_BUTTON = 62,
	R_TREE = 65,
	R_TREE_ITEM = 91,
	R_TREE_TABLE = 66,
};

static bool has(const uint32_t st[2], unsigned bit) {
	return (st[bit / 32] >> (bit % 32)) & 1u;
}

uint32_t vitrin_a11y_map_role(uint32_t atspi_role, const uint32_t atspi_states[2],
		bool says_alert) {
	if (atspi_role >= sizeof(role_map) / sizeof(role_map[0])) {
		return VITRIN_VIEW_NODE_ROLE_UNKNOWN; /* a role newer than this table */
	}
	if ((atspi_role == R_ENTRY || atspi_role == R_TEXT) && has(atspi_states, S_MULTI_LINE)) {
		return VITRIN_VIEW_NODE_ROLE_MULTILINE_TEXT_INPUT;
	}
	if (atspi_role == R_ALERT && says_alert) {
		return VITRIN_VIEW_NODE_ROLE_ALERT;
	}
	return role_map[atspi_role];
}

bool vitrin_a11y_is_alert(uint32_t r) {
	return r == R_ALERT;
}

bool vitrin_a11y_says_alert(const char *v) {
	static const char space[] = " \t\n\f\r"; /* HTML's */
	for (v += strspn(v, space); *v != '\0'; v += strspn(v, space)) {
		size_t len = strcspn(v, space);
		if (len == strlen("alert") && strncasecmp(v, "alert", len) == 0) {
			return true;
		}
		if (len == strlen("alertdialog") && strncasecmp(v, "alertdialog", len) == 0) {
			return false;
		}
		v += len;
	}
	return false;
}

bool vitrin_a11y_is_list(uint32_t r) {
	return r == R_LIST || r == R_LIST_BOX || r == R_TABLE || r == R_TREE || r == R_TREE_TABLE;
}

bool vitrin_a11y_is_row(uint32_t r) {
	return r == R_LIST_ITEM || r == R_TABLE_ROW || r == R_TREE_ITEM;
}

/* ---- states ---------------------------------------------------------------- */

/* The AT-SPI states that name a node_state outright. */
static const struct {
	unsigned bit;
	uint32_t state;
} direct[] = {
	{S_FOCUSED, VITRIN_VIEW_NODE_STATE_FOCUSED},
	{S_READ_ONLY, VITRIN_VIEW_NODE_STATE_READ_ONLY},
	{S_REQUIRED, VITRIN_VIEW_NODE_STATE_REQUIRED},
	{S_MODAL, VITRIN_VIEW_NODE_STATE_MODAL},
	{S_BUSY, VITRIN_VIEW_NODE_STATE_BUSY},
	{S_VISITED, VITRIN_VIEW_NODE_STATE_VISITED},
	{S_MULTISELECTABLE, VITRIN_VIEW_NODE_STATE_MULTISELECTABLE},
	{S_CHECKABLE, VITRIN_VIEW_NODE_STATE_CHECKABLE},
	{S_EXPANDABLE, VITRIN_VIEW_NODE_STATE_EXPANDABLE},
	{S_SELECTABLE, VITRIN_VIEW_NODE_STATE_SELECTABLE},
	{S_SELECTED, VITRIN_VIEW_NODE_STATE_SELECTED},
	{S_EXPANDED, VITRIN_VIEW_NODE_STATE_EXPANDED},
	{S_INVALID_ENTRY, VITRIN_VIEW_NODE_STATE_INVALID},
};

static bool is_toggle_role(uint32_t r) {
	return r == R_CHECK_BOX || r == R_CHECK_MENU_ITEM || r == R_RADIO_BUTTON ||
	       r == R_RADIO_MENU_ITEM || r == R_SWITCH || r == R_TOGGLE_BUTTON;
}

static int cmp_u32(const void *a, const void *b) {
	uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
	return x < y ? -1 : x > y;
}

size_t vitrin_a11y_map_states(uint32_t role, const uint32_t st[2],
		uint32_t out[VITRIN_TREE_MAX_STATES]) {
	bool set[VITRIN_VIEW_NODE_STATE_INVALID_SPELLING + 1] = {0};
	for (size_t i = 0; i < sizeof(direct) / sizeof(direct[0]); i++) {
		if (has(st, direct[i].bit)) {
			set[direct[i].state] = true;
		}
	}
	/* A toggle is checkable whatever its value (the schema's "find by
	 * checkable finds every toggle"); AT-SPI says so by role more often
	 * than by CHECKABLE. A toggle button says "on" with PRESSED, which is
	 * what AccessKit's adapter turns Toggled::True into for one. */
	bool toggle = is_toggle_role(role) || has(st, S_CHECKABLE);
	if (toggle) {
		set[VITRIN_VIEW_NODE_STATE_CHECKABLE] = true;
		if (has(st, S_CHECKED) || (role == R_TOGGLE_BUTTON && has(st, S_PRESSED))) {
			set[VITRIN_VIEW_NODE_STATE_CHECKED] = true;
		}
		/* INDETERMINATE is mixed only on a toggle: on a progress bar it
		 * means "no known value", which is no state of the schema's. */
		if (has(st, S_INDETERMINATE)) {
			set[VITRIN_VIEW_NODE_STATE_MIXED] = true;
		}
	}
	/* The implied states 12-semantic-nodes.md requires a normalizer to
	 * emit with the state that implies them. */
	if (set[VITRIN_VIEW_NODE_STATE_EXPANDED]) {
		set[VITRIN_VIEW_NODE_STATE_EXPANDABLE] = true;
	}
	if (set[VITRIN_VIEW_NODE_STATE_SELECTED]) {
		set[VITRIN_VIEW_NODE_STATE_SELECTABLE] = true;
	}
	/* AT-SPI says disabled and hidden by ABSENCE: AccessKit's adapter sets
	 * ENABLED and SENSITIVE on every node that is not disabled, and VISIBLE
	 * on every node that is not hidden. The application object is the one
	 * node no toolkit gives those states to -- it is not a widget -- so it
	 * is never read as disabled or hidden. */
	if (role != R_APPLICATION) {
		if (!has(st, S_ENABLED) && !has(st, S_SENSITIVE)) {
			set[VITRIN_VIEW_NODE_STATE_DISABLED] = true;
		}
		if (!has(st, S_VISIBLE)) {
			set[VITRIN_VIEW_NODE_STATE_HIDDEN] = true;
		}
	}
	size_t n = 0;
	for (uint32_t v = 0; v < sizeof(set) / sizeof(set[0]); v++) {
		if (set[v]) {
			out[n++] = v;
		}
	}
	qsort(out, n, sizeof(out[0]), cmp_u32); /* already ascending; kept for the contract */
	return n;
}

/* ---- properties ------------------------------------------------------------ */

/* Length of the valid UTF-8 sequence at `p` (RFC 3629: no overlongs, no
 * surrogates, nothing past U+10FFFF), or 0 when it is not one. */
static size_t utf8_seq(const unsigned char *p) {
	unsigned char c = p[0];
	if (c < 0x80) {
		return 1;
	}
	if (c >= 0xC2 && c <= 0xDF) {
		return (p[1] & 0xC0) == 0x80 ? 2 : 0;
	}
	if (c >= 0xE0 && c <= 0xEF) {
		unsigned char lo = c == 0xE0 ? 0xA0 : 0x80, hi = c == 0xED ? 0x9F : 0xBF;
		return p[1] >= lo && p[1] <= hi && (p[2] & 0xC0) == 0x80 ? 3 : 0;
	}
	if (c >= 0xF0 && c <= 0xF4) {
		unsigned char lo = c == 0xF0 ? 0x90 : 0x80, hi = c == 0xF4 ? 0x8F : 0xBF;
		return p[1] >= lo && p[1] <= hi && (p[2] & 0xC0) == 0x80 && (p[3] & 0xC0) == 0x80
			       ? 4
			       : 0;
	}
	return 0;
}

size_t vitrin_a11y_clean(const char *in, char *out, size_t max) {
	size_t n = 0;
	const unsigned char *p = (const unsigned char *)(in != NULL ? in : "");
	while (*p != '\0') {
		size_t k = utf8_seq(p);
		if (k == 0) {
			break; /* the rest is not text: stop rather than guess */
		}
		if (k == 3 && p[0] == 0xEF && p[1] == 0xBF && p[2] == 0xBC) {
			p += 3; /* U+FFFC OBJECT REPLACEMENT CHARACTER: a child's place */
			continue;
		}
		if (n + k > max) {
			break;
		}
		memcpy(out + n, p, k);
		n += k;
		p += k;
	}
	out[n] = '\0';
	return n;
}

size_t vitrin_a11y_clean_string(const char *in, char out[VITRIN_TREE_MAX_STRING + 1]) {
	return vitrin_a11y_clean(in, out, VITRIN_TREE_MAX_STRING);
}

/* ---- the whole tree -------------------------------------------------------- */

struct scratch {
	uint32_t states[VITRIN_TREE_MAX_STATES];
	char name[VITRIN_TREE_MAX_STRING + 1];
	char desc[VITRIN_TREE_MAX_STRING + 1];
	char value[VITRIN_TREE_MAX_STRING + 1];
	uint8_t key[VITRIN_TREE_MAX_SOURCE_KEY];
};

/* What of nodes[i] the payload carries. */
struct plan {
	uint32_t id;
	uint32_t runs; /* the first so many of its text's runs */
	bool mark;     /* and the run that says the text goes on */
	uint32_t depth;
	uint32_t list; /* 1 + the nearest list or row above it; 0 when none is */
	/* Of a list, or of a row with rows of its own (plan_rows). */
	uint32_t rows;     /* rows of its that are in `nodes` */
	uint32_t set_size; /* the largest any of them gave, or 0 */
	bool mixed;        /* they do not all give the same */
	bool markup;       /* it, or one of them, is an element of a web page */
	uint32_t total;    /* the rows it has, or 0 when the app said no such thing */
};

/* Whether the node's text is in runs, not in its `value`. */
static bool in_runs(const struct vitrin_atspi_node *a) {
	return a->runs != NULL && (a->runs->n > 0 || a->runs->cut);
}

/* The node's `source_key` in `key`, or 0 when it has none. */
static size_t source_key(const struct vitrin_atspi_node *a,
		uint8_t key[VITRIN_TREE_MAX_SOURCE_KEY]) {
	if (a->bus == NULL || a->path == NULL) {
		return 0;
	}
	size_t bl = strlen(a->bus), pl = strlen(a->path);
	if (bl + 1 + pl > VITRIN_TREE_MAX_SOURCE_KEY) {
		return 0;
	}
	memcpy(key, a->bus, bl);
	key[bl] = 0;
	memcpy(key + bl + 1, a->path, pl);
	return bl + 1 + pl;
}

/* Fill `t` (which points into `sc` and at `v`) for a run of `a`'s text: `len`
 * bytes at `v`, numbered `run`; NULL and 0 for the one that says the text goes
 * on. Its key is its parent's, one NUL and the number in decimal: a node's own
 * key has one NUL and its path has none, so no node's is equal to it. */
static void normalize_run(const struct vitrin_atspi_node *a, uint32_t run, const char *v, size_t len,
		struct scratch *sc, struct vitrin_tree_node *t) {
	memset(t, 0, sizeof(*t));
	t->role = VITRIN_VIEW_NODE_ROLE_TEXT_RUN;
	t->value = v;
	t->value_len = len;
	size_t kl = source_key(a, sc->key);
	char num[12];
	size_t nl = (size_t)snprintf(num, sizeof(num), "%" PRIu32, run);
	if (kl > 0 && kl + 1 + nl <= VITRIN_TREE_MAX_SOURCE_KEY) {
		sc->key[kl] = 0;
		memcpy(sc->key + kl + 1, num, nl);
		t->source_key = sc->key;
		t->source_key_len = kl + 1 + nl;
	}
}

/* Bytes a run adds to the payload: its record, and its id in its parent's. */
static size_t run_size(const struct vitrin_atspi_node *a, uint32_t run, const char *v, size_t len,
		struct scratch *sc) {
	struct vitrin_tree_node t;
	normalize_run(a, run, v, len, sc, &t);
	return vitrin_tree_record_size(&t) + 4;
}

/* Fill `t` (which points into `sc`) for nodes[i], its children the ones among
 * the first `kept` nodes. `kids` has room for the node's runs, the mark and
 * nodes[i].n_kids ids. */
static void normalize(const struct vitrin_atspi_node *nodes, size_t i, size_t kept,
		const struct plan *plans, struct scratch *sc, uint32_t *kids,
		struct vitrin_tree_node *t) {
	const struct vitrin_atspi_node *a = &nodes[i];
	memset(t, 0, sizeof(*t));
	t->id = plans[i].id;
	t->role = vitrin_a11y_map_role(a->role, a->states, a->says_alert);
	if (a->has_extents && a->extents[2] >= 0 && a->extents[3] >= 0) {
		t->has_bounds = true;
		t->x = a->extents[0];
		t->y = a->extents[1];
		t->width = (uint32_t)a->extents[2];
		t->height = (uint32_t)a->extents[3];
	}
	t->n_states = vitrin_a11y_map_states(a->role, a->states, sc->states);
	/* in_transition (0x8000) is above every derived state, so appending it
	 * keeps the list ascending. Only a node with bounds can be mid-move. */
	if (a->in_transition && t->has_bounds && t->n_states < VITRIN_TREE_MAX_STATES) {
		sc->states[t->n_states++] = VITRIN_VIEW_NODE_STATE_IN_TRANSITION;
	}
	t->states = sc->states;
	size_t nk = plans[i].runs + (plans[i].mark ? 1 : 0);
	for (size_t k = 0; k < nk; k++) {
		kids[k] = plans[i].id + 1 + (uint32_t)k;
	}
	t->children_omitted = a->omitted;
	for (size_t k = 0; k < a->n_kids; k++) {
		if (a->kids[k] < kept) {
			kids[nk++] = plans[a->kids[k]].id;
		} else {
			t->children_omitted++;
		}
	}
	t->kids = kids;
	t->n_kids = nk;
	const struct plan *p = &plans[i], *list = p->list > 0 ? &plans[p->list - 1] : p;
	/* A place counted among the elements that are there is no place in the
	 * list: in a web page it goes with a total only. Nor is one in a group of
	 * several that each number their own rows. */
	if (vitrin_a11y_is_row(a->role) && a->pos_in_set > 0 && !list->mixed &&
			(!list->markup || list->total > 0)) {
		t->has_position = true;
		t->position_in_set = a->pos_in_set - 1;
	}
	if (a->role == R_TABLE || a->role == R_TREE_TABLE) {
		t->row_count = p->total;
	} else {
		t->size_of_set = p->total;
	}
	t->name_len = vitrin_a11y_clean_string(a->name, sc->name);
	t->name = t->name_len > 0 ? sc->name : NULL;
	t->description_len = vitrin_a11y_clean_string(a->desc, sc->desc);
	t->description = t->description_len > 0 ? sc->desc : NULL;
	if (a->text != NULL && !in_runs(a)) {
		t->value_len = vitrin_a11y_clean_string(a->text, sc->value);
	}
	t->value = t->value_len > 0 ? sc->value : NULL;
	t->source_key_len = source_key(a, sc->key);
	t->source_key = t->source_key_len > 0 ? sc->key : NULL;
}

/* Rows that are not in the tree (P2.1.12; the schema page has the rules).
 *
 * AT-SPI says how many rows a list has in four places, and no toolkit in all of
 * them: `setsize` on each row, `child-item-count` on the list, and the Table
 * interface's NRows. Measured 2026-12-29: GTK 4.22 gives the first, from its
 * model; Firefox the first two, and NRows for the rows in the page; GTK 3 the
 * last, for its model. The total is the largest, so a list is called whole only
 * if none of them says that there is more.
 *
 * It is dropped where it cannot tell a whole list from one with missing rows:
 *
 *   - In a web page, unless it is over the rows given. Firefox answers with the
 *     number of elements when the page declares nothing, even for the
 *     `aria-setsize="-1"` that says the page does not know: a virtualized list
 *     of 20 drawn rows then says 20.
 *   - Where a list's rows disagree (two groups, each numbering its own), unless
 *     it is over them: the largest group's size may equal the rows given of all
 *     of them by chance. */
static void plan_rows(const struct vitrin_atspi_node *nodes, size_t n, struct plan *plans) {
	for (size_t i = 0; i < n; i++) {
		const struct vitrin_atspi_node *a = &nodes[i];
		struct plan *p = &plans[i];
		bool row = vitrin_a11y_is_row(a->role);
		p->markup |= a->markup;
		if (row && p->list > 0) {
			struct plan *l = &plans[p->list - 1];
			l->mixed |= l->rows > 0 && a->set_size != l->set_size;
			l->set_size = a->set_size > l->set_size ? a->set_size : l->set_size;
			l->markup |= a->markup;
			l->rows++;
		}
		uint32_t list = row || vitrin_a11y_is_list(a->role) ? (uint32_t)i + 1 : p->list;
		for (size_t k = 0; k < a->n_kids; k++) {
			if (a->kids[k] < n) {
				plans[a->kids[k]].list = list;
				plans[a->kids[k]].depth = p->depth + 1;
			}
		}
	}
	for (size_t i = 0; i < n; i++) {
		const struct vitrin_atspi_node *a = &nodes[i];
		struct plan *p = &plans[i];
		if (!vitrin_a11y_is_list(a->role) && !vitrin_a11y_is_row(a->role)) {
			continue;
		}
		uint32_t items = a->role == R_TABLE_ROW ? 0 : a->item_count; /* its cells */
		uint32_t total = p->set_size > items ? p->set_size : items;
		total = total > a->n_rows ? total : a->n_rows;
		/* What the page may have been counted to: what the shim left out of
		 * the tree was in it. */
		uint64_t given = (uint64_t)p->rows + (p->markup ? a->omitted : 0);
		if (total > given || (total == given && !p->markup && !p->mixed)) {
			p->total = total;
		}
	}
}

/* The runs that hold the first bytes of a text, as many as a `value` holds. */
static uint32_t first_runs(const struct vitrin_text_runs *r) {
	uint32_t n = 0;
	for (size_t held = 0; n < r->n && held < VITRIN_TREE_MAX_STRING; n++) {
		held += r->runs[n].len;
	}
	return n;
}

/* Give the rest of a text's runs the room `*total` bytes and `*count` nodes
 * leave. Its first runs and the mark are in both already, so a text always has
 * room to say it goes on. */
static void plan_runs(const struct vitrin_atspi_node *a, struct plan *p, size_t *total,
		size_t *count, struct scratch *sc) {
	const struct vitrin_text_runs *r = a->runs;
	size_t mark = run_size(a, 0, NULL, 0, sc), rest = 0, n_rest = r->n - p->runs;
	for (size_t k = p->runs; k < r->n; k++) {
		rest += run_size(a, r->runs[k].id, r->text, r->runs[k].len, sc);
	}
	if (!r->cut && *total - mark + rest <= VITRIN_TREE_MAX_BYTES &&
			*count - 1 + n_rest <= VITRIN_TREE_MAX_NODES) {
		p->mark = false;
		p->runs = (uint32_t)r->n;
		*total += rest - mark;
		*count += n_rest - 1;
		return;
	}
	for (p->mark = true; p->runs < r->n && *count < VITRIN_TREE_MAX_NODES; p->runs++) {
		const struct vitrin_text_run *run = &r->runs[p->runs];
		size_t size = run_size(a, run->id, r->text, run->len, sc);
		if (*total + size > VITRIN_TREE_MAX_BYTES) {
			break;
		}
		*total += size;
		(*count)++;
	}
}

bool vitrin_a11y_serialize(const struct vitrin_atspi_node *nodes, size_t n, uint8_t **out,
		size_t *len, size_t *kept_out) {
	*out = NULL;
	*len = 0;
	struct scratch *sc = malloc(sizeof(*sc));
	size_t max_kids = 0;
	for (size_t i = 0; i < n; i++) {
		size_t k = nodes[i].n_kids + (in_runs(&nodes[i]) ? nodes[i].runs->n + 1 : 0);
		max_kids = k > max_kids ? k : max_kids;
	}
	uint32_t *kids = malloc((max_kids > 0 ? max_kids : 1) * sizeof(*kids));
	struct plan *plans = calloc(n > 0 ? n : 1, sizeof(*plans));
	if (sc == NULL || kids == NULL || plans == NULL) {
		free(sc);
		free(kids);
		free(plans);
		return false;
	}

	plan_rows(nodes, n, plans);

	/* Pass 1: the longest preorder prefix within the bounds. Each record is
	 * sized with its FULL child list, which filtering can only shorten, so
	 * the kept prefix fits whatever the filter removes. A text in runs is
	 * counted as its first runs and the mark. A cut leaves a mark on each node
	 * that lost a child, all of them above the first one left out, so while more
	 * nodes follow there is room for one on every node above the next. */
	size_t kept = 0, total = VITRIN_TREE_HEADER_LEN, count = 0;
	struct vitrin_tree_node t;
	while (kept < n) {
		const struct vitrin_atspi_node *a = &nodes[kept];
		normalize(nodes, kept, n, plans, sc, kids, &t);
		size_t size = vitrin_tree_record_size(&t), records = 1;
		if (in_runs(a)) {
			const struct vitrin_text_runs *r = a->runs;
			plans[kept].runs = first_runs(r);
			for (uint32_t k = 0; k < plans[kept].runs; k++) {
				size += run_size(a, r->runs[k].id, r->text, r->runs[k].len, sc);
			}
			size += run_size(a, 0, NULL, 0, sc);
			records += plans[kept].runs + 1;
		}
		size_t marks = kept + 1 < n ? COUNT_PROP_SIZE * ((size_t)plans[kept].depth + 1) : 0;
		if (total + size + marks > VITRIN_TREE_MAX_BYTES ||
				count + records > VITRIN_TREE_MAX_NODES) {
			break;
		}
		total += size;
		count += records;
		kept++;
	}

	for (size_t i = 0; i < kept; i++) {
		for (size_t k = 0; nodes[i].omitted == 0 && k < nodes[i].n_kids; k++) {
			if (nodes[i].kids[k] >= kept) {
				total += COUNT_PROP_SIZE;
				break;
			}
		}
	}

	/* Pass 2: the rest of the texts' runs, in what room that leaves, and every
	 * id. */
	uint32_t next = 1;
	for (size_t i = 0; i < kept; i++) {
		if (in_runs(&nodes[i])) {
			plan_runs(&nodes[i], &plans[i], &total, &count, sc);
		}
		plans[i].id = next;
		next += 1 + plans[i].runs + (plans[i].mark ? 1 : 0);
	}

	/* Pass 3: write it. */
	struct vitrin_tree_buf b = {0};
	vitrin_tree_begin(&b, next - 1, kept > 0 ? 1u : 0u);
	for (size_t i = 0; i < kept; i++) {
		normalize(nodes, i, kept, plans, sc, kids, &t);
		vitrin_tree_put(&b, &t);
		const char *text = plans[i].runs > 0 ? nodes[i].runs->text : NULL;
		for (uint32_t k = 0; k < plans[i].runs; k++) {
			const struct vitrin_text_run *run = &nodes[i].runs->runs[k];
			normalize_run(&nodes[i], run->id, text, run->len, sc, &t);
			t.id = plans[i].id + 1 + k;
			vitrin_tree_put(&b, &t);
			text += run->len;
		}
		if (plans[i].mark) {
			normalize_run(&nodes[i], 0, NULL, 0, sc, &t);
			t.id = plans[i].id + 1 + plans[i].runs;
			vitrin_tree_put(&b, &t);
		}
	}
	free(sc);
	free(kids);
	free(plans);
	if (b.failed) {
		free(b.data);
		return false;
	}
	*out = b.data;
	*len = b.len;
	if (kept_out != NULL) {
		*kept_out = kept;
	}
	return true;
}
