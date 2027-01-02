// SPDX-License-Identifier: MPL-2.0
/*
 * a11y_normalize.c -- the golden normalization fixtures (P2.1.5, issue #327).
 *
 * A fixture is a pair under tests/golden/a11y/:
 *
 *   NAME.atspi  an AT-SPI dump recorded from a real app running in the real
 *               shim: the collector's own mirror dump (`--a11y-mirror`, its
 *               format documented at write_dump in src/a11y.c), headed by
 *               `#` lines that name the app and how it was recorded;
 *   NAME.vtree  the `canonical_v1` payload that dump normalizes to.
 *
 * The dump is replayed through src/a11y_norm.c -- the code the shim runs,
 * linked in, not a copy -- with the same snapshot rules as the shim's
 * push_tree (src/a11y.c): roots in (bus, path) byte order under a synthetic
 * `application` root when there is more than one, and a node reached a
 * second time dropped where it reappears.
 *
 * Usage:
 *   a11y-normalize DUMP OUT        normalize one dump into OUT
 *   a11y-normalize --check DIR     every DIR/NAME.atspi must normalize
 *                                  byte-identically to DIR/NAME.vtree; also
 *                                  checks the worked examples of
 *                                  docs/protocol/12-semantic-nodes.md and
 *                                  what src/a11y_runs.c promises of a text
 *                                  over 4096 bytes
 *
 * With VITRIN_REGEN_GOLDEN=1 set, --check REWRITES each .vtree before
 * comparing. That variable is set by `cargo xtask bless` and by nothing
 * else: a .vtree is regenerated through bless, never edited by hand.
 */
#define _GNU_SOURCE

#include <dirent.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "a11y_norm.h"
#include "vitrin-protocol.h"

#define MAX_DEPTH 256 /* src/a11y.c's A11Y_MAX_DEPTH */

struct pnode {
	char *key; /* "bus path" */
	char *src; /* the same, its space a NUL: n.bus and n.path point into it */
	int depth;
	struct vitrin_atspi_node n;
	char *name, *desc, *text;
	struct vitrin_text_runs runs;
	uint32_t *kids;
	size_t n_kids, cap_kids;
};

static void die(const char *what, const char *ctx) {
	fprintf(stderr, "a11y-normalize: %s: %s\n", ctx, what);
	exit(1);
}

/* A <q> field: "..." with \" \\ and \u00XX escapes. Advances *p. */
static char *parse_quoted(const char **p, const char *ctx) {
	const char *s = *p;
	if (*s != '"') {
		die("expected a quoted string", ctx);
	}
	s++;
	size_t cap = 64, n = 0;
	char *out = malloc(cap);
	while (*s != '"') {
		if (*s == '\0' || *s == '\n') {
			die("unterminated string", ctx);
		}
		char c = *s++;
		if (c == '\\') {
			if (*s == '"' || *s == '\\') {
				c = *s++;
			} else if (*s == 'u' && strncmp(s, "u00", 3) == 0) {
				unsigned v = 0;
				if (sscanf(s + 3, "%2x", &v) != 1) {
					die("bad \\u escape", ctx);
				}
				c = (char)v;
				s += 5;
			} else {
				die("bad escape", ctx);
			}
		}
		if (n + 2 > cap) {
			cap *= 2;
			out = realloc(out, cap);
		}
		out[n++] = c;
	}
	out[n] = '\0';
	*p = s + 1;
	return out;
}

static const char *expect(const char *s, const char *field, const char *ctx) {
	size_t k = strlen(field);
	if (strncmp(s, field, k) != 0) {
		die(field, ctx);
	}
	return s + k;
}

/* Parse the dump into preorder nodes; returns their count. */
static size_t parse_dump(const char *path, struct pnode **out) {
	FILE *f = fopen(path, "r");
	if (f == NULL) {
		die("cannot open", path);
	}
	struct pnode *v = NULL;
	size_t n = 0, cap = 0;
	char *line = NULL;
	size_t lcap = 0;
	int skip_below = -1; /* skipping a repeated node's subtree */
	while (getline(&line, &lcap, f) > 0) {
		if (line[0] == '#' || line[0] == '\n') {
			continue;
		}
		const char *s = line;
		int indent = 0;
		while (*s == ' ') {
			s++;
			indent++;
		}
		int depth = indent / 2;
		if (skip_below >= 0 && depth > skip_below) {
			continue;
		}
		skip_below = -1;
		const char *sp1 = strchr(s, ' ');
		const char *sp2 = sp1 != NULL ? strchr(sp1 + 1, ' ') : NULL;
		if (sp2 == NULL) {
			die("expected `bus path fields`", line);
		}
		char *key = strndup(s, (size_t)(sp2 - s));
		bool seen = false;
		for (size_t i = 0; i < n && !seen; i++) {
			seen = strcmp(v[i].key, key) == 0;
		}
		if (seen || depth > MAX_DEPTH) {
			free(key);
			skip_below = depth;
			continue;
		}
		if (n == cap) {
			cap = cap == 0 ? 256 : cap * 2;
			v = realloc(v, cap * sizeof(*v));
		}
		struct pnode *p = &v[n++];
		memset(p, 0, sizeof(*p));
		p->key = key;
		p->src = strdup(key);
		p->src[sp1 - s] = '\0';
		p->n.bus = p->src;
		p->n.path = p->src + (sp1 - s) + 1;
		p->depth = depth;
		s = expect(sp2 + 1, "role=", line);
		p->n.role = (uint32_t)strtoul(s, (char **)&s, 10);
		s = expect(s, " states=", line);
		unsigned w0 = 0, w1 = 0;
		if (sscanf(s, "%8x.%8x", &w0, &w1) != 2) {
			die("bad states", line);
		}
		p->n.states[0] = w0;
		p->n.states[1] = w1;
		s = expect(s + 17, " name=", line);
		p->name = parse_quoted(&s, line);
		s = expect(s, " desc=", line);
		p->desc = parse_quoted(&s, line);
		s = expect(s, " text=", line);
		if (*s == '-') {
			p->text = NULL;
			s++;
		} else {
			p->text = parse_quoted(&s, line);
		}
		s = expect(s, " ext=", line);
		if (*s == '-') {
			p->n.has_extents = false;
		} else {
			int32_t *e = p->n.extents;
			if (sscanf(s, "%" SCNd32 ",%" SCNd32 ",%" SCNd32 ",%" SCNd32, &e[0], &e[1], &e[2],
					&e[3]) != 4) {
				die("bad ext", line);
			}
			p->n.has_extents = true;
		}
		/* Not in a dump recorded before the collector read it (P2.1.12). */
		bool says_alert = strstr(s, " alert=1") != NULL;
		s = strstr(s, " rows=");
		int markup = 0;
		if (s != NULL && sscanf(s, " rows=%" SCNu32 ",%" SCNu32 ",%" SCNu32 ",%" SCNu32 ",%d",
				&p->n.pos_in_set, &p->n.set_size, &p->n.item_count, &p->n.n_rows,
				&markup) != 5) {
			die("bad rows", line);
		}
		p->n.markup = markup != 0;
		p->n.says_alert = says_alert;
		p->n.name = p->name;
		p->n.desc = p->desc;
		p->n.text = p->text;
	}
	free(line);
	fclose(f);
	*out = v;
	return n;
}

static void add_kid(struct pnode *p, uint32_t idx) {
	if (p->n_kids == p->cap_kids) {
		p->cap_kids = p->cap_kids == 0 ? 4 : p->cap_kids * 2;
		p->kids = realloc(p->kids, p->cap_kids * sizeof(*p->kids));
	}
	p->kids[p->n_kids++] = idx;
}

static bool normalize_file(const char *dump, uint8_t **payload, size_t *len) {
	struct pnode *v = NULL;
	size_t n = parse_dump(dump, &v);
	size_t roots = 0;
	for (size_t i = 0; i < n; i++) {
		roots += v[i].depth == 0;
	}
	/* Several roots hang under a synthetic application node at index 0,
	 * exactly as src/a11y.c's push_tree builds it. */
	size_t off = roots > 1 ? 1 : 0;
	struct pnode synth = {0};
	synth.n.role = 75; /* ATSPI_ROLE_APPLICATION */
	struct pnode **stack = calloc(MAX_DEPTH + 2, sizeof(*stack));
	for (size_t i = 0; i < n; i++) {
		if (v[i].depth == 0) {
			if (off) {
				add_kid(&synth, (uint32_t)(i + off));
			}
		} else {
			if (stack[v[i].depth - 1] == NULL) {
				die("a node deeper than its parent's depth + 1", v[i].key);
			}
			add_kid(stack[v[i].depth - 1], (uint32_t)(i + off));
		}
		stack[v[i].depth] = &v[i];
		for (int d = v[i].depth + 1; d <= MAX_DEPTH + 1; d++) {
			stack[d] = NULL;
		}
	}
	free(stack);
	struct vitrin_atspi_node *nodes = calloc(n + off + 1, sizeof(*nodes));
	if (off) {
		nodes[0] = synth.n;
		nodes[0].kids = synth.kids;
		nodes[0].n_kids = synth.n_kids;
	}
	for (size_t i = 0; i < n; i++) {
		nodes[i + off] = v[i].n;
		nodes[i + off].kids = v[i].kids;
		nodes[i + off].n_kids = v[i].n_kids;
		if (!vitrin_text_runs_update(&v[i].runs, v[i].text, false)) {
			die("out of memory", dump);
		}
		nodes[i + off].runs = &v[i].runs;
	}
	size_t kept = 0;
	bool ok = vitrin_a11y_serialize(nodes, n + off, payload, len, &kept);
	for (size_t i = 0; i < n; i++) {
		free(v[i].key);
		free(v[i].src);
		free(v[i].name);
		free(v[i].desc);
		free(v[i].text);
		vitrin_text_runs_clear(&v[i].runs);
		free(v[i].kids);
	}
	free(synth.kids);
	free(v);
	free(nodes);
	return ok;
}

static bool read_file(const char *path, uint8_t **data, size_t *len) {
	FILE *f = fopen(path, "rb");
	if (f == NULL) {
		return false;
	}
	size_t cap = 4096, n = 0;
	uint8_t *b = malloc(cap);
	size_t r;
	while ((r = fread(b + n, 1, cap - n, f)) > 0) {
		n += r;
		if (n == cap) {
			cap *= 2;
			b = realloc(b, cap);
		}
	}
	fclose(f);
	*data = b;
	*len = n;
	return true;
}

static void write_file(const char *path, const uint8_t *data, size_t len) {
	FILE *f = fopen(path, "wb");
	if (f == NULL || fwrite(data, 1, len, f) != len || fclose(f) != 0) {
		die("cannot write", path);
	}
}

/* The two worked examples of docs/protocol/12-semantic-nodes.md, byte for
 * byte, through the same encoder. */
static int check_worked_examples(void) {
	static const uint8_t empty[] = {0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
	static const uint8_t ok_button[] = {
		0x56, 0x54, 0x52, 0x45, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00,
		0x00, 0x00, 0x32, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x12, 0x00, 0x00, 0x00,
		0x01, 0x00, 0x00, 0x00, 0x0a, 0x00, 0x00, 0x00, 0x14, 0x00, 0x00, 0x00, 0x50, 0x00,
		0x00, 0x00, 0x1e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
		0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x4f, 0x4b,
	};
	int bad = 0;
	uint8_t *p = NULL;
	size_t len = 0, kept = 0;
	if (!vitrin_a11y_serialize(NULL, 0, &p, &len, &kept) || len != sizeof(empty) ||
			memcmp(p, empty, len) != 0) {
		fprintf(stderr, "FAIL: the empty tree is not the schema page's 16 bytes\n");
		bad++;
	}
	free(p);

	struct vitrin_tree_buf b = {0};
	struct vitrin_tree_node t = {
		.id = 1,
		.role = VITRIN_VIEW_NODE_ROLE_BUTTON,
		.has_bounds = true,
		.x = 10,
		.y = 20,
		.width = 80,
		.height = 30,
		.name = "OK",
		.name_len = 2,
	};
	vitrin_tree_begin(&b, 1, 1);
	vitrin_tree_put(&b, &t);
	if (b.failed || b.len != sizeof(ok_button) || memcmp(b.data, ok_button, b.len) != 0) {
		fprintf(stderr, "FAIL: the \"OK\" button is not the schema page's 70 bytes\n");
		bad++;
	}
	free(b.data);
	if (bad == 0) {
		printf("ok: the schema page's two worked examples, byte for byte\n");
	}
	return bad;
}

/* The normalizer's own edges, which no recorded app reaches on purpose. */
static int check_edges(void) {
	int bad = 0;
	char out[VITRIN_TREE_MAX_STRING + 1];
	/* U+FFFC goes; the text around it stays. */
	if (vitrin_a11y_clean_string("a\xEF\xBF\xBC" "b", out) != 2 || strcmp(out, "ab") != 0) {
		fprintf(stderr, "FAIL: U+FFFC is not removed\n");
		bad++;
	}
	/* An invalid sequence ends the string (an overlong NUL here). */
	if (vitrin_a11y_clean_string("ok\xC0\x80tail", out) != 2) {
		fprintf(stderr, "FAIL: an invalid UTF-8 sequence is carried\n");
		bad++;
	}
	/* 4096 bytes at most, cut on a character boundary: 4095 'x' then a
	 * two-byte character must stop at 4095. */
	char *big = malloc(VITRIN_TREE_MAX_STRING + 8);
	memset(big, 'x', VITRIN_TREE_MAX_STRING - 1);
	strcpy(big + VITRIN_TREE_MAX_STRING - 1, "\xC3\xA9zz");
	if (vitrin_a11y_clean_string(big, out) != VITRIN_TREE_MAX_STRING - 1) {
		fprintf(stderr, "FAIL: the 4096-byte cut splits a character\n");
		bad++;
	}
	free(big);
	/* An implied state: expanded brings expandable. */
	uint32_t st[VITRIN_TREE_MAX_STATES];
	uint32_t in[2] = {(1u << 8) | (1u << 10) | (1u << 30), 0}; /* enabled expanded visible */
	size_t n = vitrin_a11y_map_states(40 /* panel */, in, st);
	bool expandable = false;
	for (size_t i = 0; i < n; i++) {
		expandable |= st[i] == VITRIN_VIEW_NODE_STATE_EXPANDABLE;
	}
	if (!expandable) {
		fprintf(stderr, "FAIL: expanded does not imply expandable\n");
		bad++;
	}
	/* The node bound: a chain longer than the payload allows keeps a
	 * preorder prefix, root included, and its last child list is cut. */
	size_t total = VITRIN_TREE_MAX_NODES + 10;
	struct vitrin_atspi_node *chain = calloc(total, sizeof(*chain));
	uint32_t *next = calloc(total, sizeof(*next));
	for (size_t i = 0; i < total; i++) {
		chain[i].role = 40;
		chain[i].states[0] = (1u << 8) | (1u << 30);
		if (i + 1 < total) {
			next[i] = (uint32_t)(i + 1);
			chain[i].kids = &next[i];
			chain[i].n_kids = 1;
		}
	}
	uint8_t *p = NULL;
	size_t len = 0, kept = 0;
	if (!vitrin_a11y_serialize(chain, total, &p, &len, &kept) || kept != VITRIN_TREE_MAX_NODES ||
			p[8] != 0 || p[9] != 0 || p[10] != 1 || p[11] != 0) {
		fprintf(stderr, "FAIL: a tree past 65536 nodes is not cut to its first 65536\n");
		bad++;
	} else {
		/* The records must account for the whole payload once the last
		 * one's child (past the bound) is cut from its list. */
		size_t off = VITRIN_TREE_HEADER_LEN;
		for (size_t i = 0; i < kept; i++) {
			uint32_t rl = (uint32_t)p[off] | (uint32_t)p[off + 1] << 8 |
				      (uint32_t)p[off + 2] << 16 | (uint32_t)p[off + 3] << 24;
			off += 4 + rl;
		}
		if (off != len) {
			fprintf(stderr, "FAIL: the cut payload's records do not account for its length\n");
			bad++;
		}
	}
	free(p);
	free(chain);
	free(next);
	if (bad == 0) {
		printf("ok: U+FFFC, invalid UTF-8, the 4096-byte cut, implied states, the node bound\n");
	}
	return bad;
}

/* AT-SPI's role `alert` is an alertdialog, unless the page wrote `alert`. */
static int check_alerts(void) {
	static const struct {
		uint32_t atspi_role;
		const char *xml_roles; /* NULL: the node has no such attribute */
		uint32_t want;
	} cases[] = {
		{2, "alert", VITRIN_VIEW_NODE_ROLE_ALERT}, /* Firefox, role=alert */
		{2, "alertdialog", VITRIN_VIEW_NODE_ROLE_ALERT_DIALOG}, /* Chromium */
		{2, NULL, VITRIN_VIEW_NODE_ROLE_ALERT_DIALOG}, /* GTK */
		{2, "", VITRIN_VIEW_NODE_ROLE_ALERT_DIALOG},
		{2, " made-up\tALERT alertdialog", VITRIN_VIEW_NODE_ROLE_ALERT},
		{2, "alertdialog alert", VITRIN_VIEW_NODE_ROLE_ALERT_DIALOG},
		{2, "alerts", VITRIN_VIEW_NODE_ROLE_ALERT_DIALOG},
		{101, "alert", VITRIN_VIEW_NODE_ROLE_ALERT}, /* Chromium, role=alert */
		{16, "alert", VITRIN_VIEW_NODE_ROLE_DIALOG}, /* no other role is moved */
	};
	int bad = 0;
	for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
		const char *said = cases[i].xml_roles;
		struct vitrin_atspi_node node = {.role = cases[i].atspi_role,
			.says_alert = said != NULL && vitrin_a11y_says_alert(said)};
		uint8_t *p = NULL;
		size_t len = 0, kept = 0;
		uint32_t got = UINT32_MAX;
		if (vitrin_a11y_serialize(&node, 1, &p, &len, &kept) && kept == 1) {
			const uint8_t *q = p + VITRIN_TREE_HEADER_LEN + 8; /* after record_len, id */
			got = (uint32_t)q[0] | (uint32_t)q[1] << 8 | (uint32_t)q[2] << 16 |
			      (uint32_t)q[3] << 24;
		}
		free(p);
		if (got != cases[i].want) {
			fprintf(stderr, "FAIL: AT-SPI role %u with xml-roles \"%s\" is role %u, not %u\n",
				cases[i].atspi_role, said != NULL ? said : "(none)", got, cases[i].want);
			bad++;
		}
	}
	if (bad == 0) {
		printf("ok: an alert and an alertdialog, whichever AT-SPI role each came as\n");
	}
	return bad;
}

/* Bounds: GetExtents is carried as given, and "no extents" in any of its
 * three forms (no Component interface, an error, AT-SPI's -1 size) is a
 * record with bit 0 clear and four zeros, as the schema page requires. */
static int check_bounds(void) {
	static const uint32_t kids[] = {1, 2};
	struct vitrin_atspi_node nodes[3] = {
		{.role = 41 /* push button */, .kids = kids, .n_kids = 2, .has_extents = true,
			.extents = {10, 20, 80, 30}},
		{.role = 41, .has_extents = true, .extents = {-1, -1, -1, -1}},
		{.role = 41, .has_extents = false, .extents = {5, 5, 5, 5}},
	};
	static const int32_t want[3][5] = {
		{1, 10, 20, 80, 30},
		{0, 0, 0, 0, 0},
		{0, 0, 0, 0, 0},
	};
	uint8_t *p = NULL;
	size_t len = 0, kept = 0;
	int bad = 0;
	if (!vitrin_a11y_serialize(nodes, 3, &p, &len, &kept) || kept != 3) {
		fprintf(stderr, "FAIL: a three-node tree did not serialize\n");
		free(p);
		return 1;
	}
	size_t off = VITRIN_TREE_HEADER_LEN;
	for (size_t i = 0; i < 3; i++) {
		int32_t got[5];
		for (size_t k = 0; k < 5; k++) {
			const uint8_t *q = p + off + 12 + 4 * k; /* record_len, id, role, then these */
			got[k] = (int32_t)((uint32_t)q[0] | (uint32_t)q[1] << 8 | (uint32_t)q[2] << 16 |
					   (uint32_t)q[3] << 24);
		}
		if (memcmp(got, want[i], sizeof(got)) != 0) {
			fprintf(stderr, "FAIL: node %zu carries bounds flag=%d %d,%d %dx%d\n", i + 1, got[0],
				got[1], got[2], got[3], got[4]);
			bad++;
		}
		uint32_t rl = (uint32_t)p[off] | (uint32_t)p[off + 1] << 8 |
			      (uint32_t)p[off + 2] << 16 | (uint32_t)p[off + 3] << 24;
		off += 4 + rl;
	}
	free(p);
	if (bad == 0) {
		printf("ok: bounds carried from GetExtents; no Component, an error and -1 are none\n");
	}
	return bad;
}

/* ---- a text over 4096 bytes (P2.2.9; a11y_runs.h, and the schema page's "A
 * text over 4096 bytes") ---- */

static uint32_t rd32(const uint8_t *q) {
	return (uint32_t)q[0] | (uint32_t)q[1] << 8 | (uint32_t)q[2] << 16 | (uint32_t)q[3] << 24;
}

/* One record of a payload, as far as these checks read it. */
struct rec {
	uint32_t id, role, flags, n_kids, n_props, n_states;
	const uint8_t *kids, *value, *key;
	uint32_t value_len, key_len;
};

/* Read the record at `*off` and move past it. */
static struct rec read_rec(const uint8_t *p, size_t *off) {
	const uint8_t *q = p + *off;
	*off += 4 + rd32(q);
	struct rec r = {.id = rd32(q + 4), .role = rd32(q + 8), .flags = rd32(q + 12)};
	r.n_states = rd32(q + 32);
	q += 36 + 4 * r.n_states;
	r.n_kids = rd32(q);
	r.kids = q + 4;
	q += 4 + 4 * r.n_kids;
	r.n_props = rd32(q);
	q += 4;
	for (uint32_t i = 0; i < r.n_props; i++) {
		uint32_t id = rd32(q), len = rd32(q + 4);
		if (id == VITRIN_VIEW_NODE_PROPERTY_VALUE) {
			r.value = q + 8;
			r.value_len = len;
		} else if (id == VITRIN_VIEW_NODE_PROPERTY_SOURCE_KEY) {
			r.key = q + 8;
			r.key_len = len;
		}
		q += 8 + len;
	}
	return r;
}

static int fail(const char *what) {
	fprintf(stderr, "FAIL: %s\n", what);
	return 1;
}

/* The text the page's rule reads from a payload: the `value` of the record at
 * `*off`, else its runs' joined, which are the records right after it. In
 * `*cut`, whether the last run says the text goes on. */
static char *read_text(const uint8_t *p, size_t *off, uint32_t *runs, bool *cut) {
	struct rec r = read_rec(p, off);
	size_t n = r.value_len;
	char *text = malloc(n + 1);
	memcpy(text, n > 0 ? r.value : (const uint8_t *)"", n);
	*runs = 0;
	*cut = false;
	for (uint32_t k = 0; k < r.n_kids; k++) {
		size_t at = *off;
		struct rec c = read_rec(p, &at);
		if (*cut || c.id != rd32(r.kids + 4 * k) || c.role != VITRIN_VIEW_NODE_ROLE_TEXT_RUN ||
				c.flags != 0 || c.n_states != 0 || c.n_kids != 0 || r.value != NULL ||
				c.n_props != (uint32_t)(c.value != NULL) + (c.key != NULL)) {
			break; /* not a run: the node's other children */
		}
		*off = at;
		text = realloc(text, n + c.value_len + 1);
		memcpy(text + n, c.value != NULL ? c.value : (const uint8_t *)"", c.value_len);
		n += c.value_len;
		*cut = c.value == NULL;
		*runs += c.value != NULL;
	}
	text[n] = '\0';
	return text;
}

/* A text input as the collector's snapshot holds one. */
static struct vitrin_atspi_node text_node(const char *text, struct vitrin_text_runs *t, bool cut) {
	if (!vitrin_text_runs_update(t, text, cut)) {
		die("out of memory", "vitrin_text_runs_update");
	}
	return (struct vitrin_atspi_node){
		.role = 61 /* text */,
		.states = {1u << 8 | 1u << 17 | 1u << 30, 0}, /* enabled multi-line visible */
		.text = text,
		.runs = t,
		.bus = ":1.2",
		.path = "/n",
	};
}

static uint8_t *encode(const struct vitrin_atspi_node *nodes, size_t n, size_t *len, size_t *kept) {
	uint8_t *p = NULL;
	if (!vitrin_a11y_serialize(nodes, n, &p, len, kept)) {
		die("out of memory", "vitrin_a11y_serialize");
	}
	return p;
}

/* The schema page's third worked example, byte for byte: a text of 4,095 'a',
 * a line break and "b", one byte more than a `value` holds. And the text one
 * byte shorter, which is a `value` and no more, as it always was. */
static int check_two_runs(void) {
	static const uint8_t field[] = {
		0x56, 0x54, 0x52, 0x45, 1, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, /* 3 nodes, root 1 */
		63, 0, 0, 0, 1, 0, 0, 0, 31, 0, 0, 0, 0, 0, 0, 0, /* id 1, multiline_text_input */
		0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,   /* no bounds */
		0, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0,   /* no states, children 2 and 3 */
		1, 0, 0, 0, 0x01, 0x80, 0, 0, 7, 0, 0, 0,         /* source_key, 7 bytes */
		':', '1', '.', '2', 0, '/', 'n',
	};
	static const uint8_t run1[] = {
		0x41, 0x10, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, /* 4161 bytes, id 2, text_run */
		0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,       /* no bounds */
		0, 0, 0, 0, 0, 0, 0, 0,                               /* no states, no children */
		2, 0, 0, 0, 3, 0, 0, 0, 0, 0x10, 0, 0,                /* value, 4096 bytes */
	};
	static const uint8_t key1[] = {
		0x01, 0x80, 0, 0, 9, 0, 0, 0, ':', '1', '.', '2', 0, '/', 'n', 0, '1',
	};
	static const uint8_t run2[] = {
		66, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, /* id 3, text_run */
		0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
		0, 0, 0, 0, 0, 0, 0, 0,
		2, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 'b', /* value, 1 byte */
		0x01, 0x80, 0, 0, 9, 0, 0, 0, ':', '1', '.', '2', 0, '/', 'n', 0, '2',
	};
	char text[4098];
	memset(text, 'a', 4095);
	strcpy(text + 4095, "\nb");
	uint8_t want[sizeof(field) + sizeof(run1) + 4096 + sizeof(key1) + sizeof(run2)], *w = want;
	w = mempcpy(w, field, sizeof(field));
	w = mempcpy(w, run1, sizeof(run1));
	w = mempcpy(w, text, 4096);
	w = mempcpy(w, key1, sizeof(key1));
	memcpy(w, run2, sizeof(run2));

	int bad = 0;
	struct vitrin_text_runs t = {0};
	struct vitrin_atspi_node n = text_node(text, &t, false);
	size_t len = 0, kept = 0;
	uint8_t *p = encode(&n, 1, &len, &kept);
	if (sizeof(want) != 4318 || len != sizeof(want) || memcmp(p, want, len) != 0) {
		bad += fail("a text of 4097 bytes is not the schema page's two runs");
	}
	free(p);
	text[4096] = '\0';
	n = text_node(text, &t, false);
	p = encode(&n, 1, &len, &kept);
	size_t off = VITRIN_TREE_HEADER_LEN;
	struct rec r = read_rec(p, &off);
	if (off != len || r.n_kids != 0 || r.value_len != 4096 || memcmp(r.value, text, 4096) != 0) {
		bad += fail("a text of 4096 bytes is not one `value`");
	}
	free(p);
	vitrin_text_runs_clear(&t);
	if (bad == 0) {
		printf("ok: the schema page's two-run text, byte for byte; one byte less is a value\n");
	}
	return bad;
}

/* The runs of one text at two times. How many differ: were taken out, put in,
 * or hold other bytes. */
static size_t runs_changed(const struct vitrin_text_runs *a, const struct vitrin_text_runs *b) {
	size_t same = 0, gone = 0, at = 0;
	for (size_t i = 0; i < a->n; at += a->runs[i++].len) {
		size_t bt = 0, k = 0;
		while (k < b->n && b->runs[k].id != a->runs[i].id) {
			bt += b->runs[k++].len;
		}
		gone += k == b->n;
		same += k < b->n && b->runs[k].len == a->runs[i].len &&
			memcmp(a->text + at, b->text + bt, a->runs[i].len) == 0;
	}
	return gone + b->n - same;
}

static struct vitrin_text_runs copy_runs(const struct vitrin_text_runs *t) {
	struct vitrin_text_runs c = *t;
	c.text = t->text != NULL ? strndup(t->text, t->len) : NULL;
	c.runs = calloc(t->n + 1, sizeof(*c.runs));
	for (size_t i = 0; i < t->n; i++) {
		c.runs[i] = t->runs[i];
	}
	return c;
}

/* What every update must leave: the text whole, in runs of whole characters
 * and legal sizes, each with an id of its own, not many more than it needs,
 * and in a text of short `lines` each beginning one. */
static const char *runs_wrong(const struct vitrin_text_runs *t, const char *text, bool lines) {
	size_t len = strlen(text), at = 0;
	if (len <= VITRIN_TREE_MAX_STRING) {
		return t->n == 0 ? NULL : "a text a `value` holds has runs";
	}
	if (t->len != len || memcmp(t->text, text, len) != 0) {
		return "the table holds another text";
	}
	for (size_t i = 0; i < t->n; at += t->runs[i++].len) {
		if (t->runs[i].len == 0 || t->runs[i].len > VITRIN_TREE_MAX_STRING ||
				((unsigned char)text[at] & 0xC0) == 0x80) {
			return "a run is empty, over 4096 bytes, or begins inside a character";
		}
		if (lines && at > 0 && text[at - 1] != '\n') {
			return "a run begins inside a short line";
		}
		for (size_t k = 0; k < i; k++) {
			if (t->runs[k].id == t->runs[i].id) {
				return "two runs have one id";
			}
		}
	}
	if (t->n > len / 512 + 2) {
		return "the text is in far more runs than it needs";
	}
	return at == len ? NULL : "the runs are not the whole text";
}

static uint32_t rnd(uint32_t *seed, uint32_t below) {
	*seed = *seed * 1664525u + 1013904223u;
	return (uint32_t)(((uint64_t)(*seed >> 8) * below) >> 24);
}

/* A random piece of text: words, some not ASCII, and now and then a line break
 * when `lines`. */
static size_t put_words(char *out, size_t bytes, bool lines, uint32_t *seed) {
	static const char *const words[] = {"a", "kiwi ", "plum, ", "\xC3\xA9", "\xE4\xB8\x96",
		"\xF0\x9F\x8D\x8E", " ", "0123456789", "\t"};
	size_t n = 0;
	while (n < bytes) {
		const char *w = lines && rnd(seed, 12) == 0 ? (rnd(seed, 4) == 0 ? "\r\n" : "\n")
			: words[rnd(seed, sizeof(words) / sizeof(words[0]))];
		n = (size_t)(stpcpy(out + n, w) - out);
	}
	return n;
}

/* Back to the first byte of the character at `at`. */
static size_t whole(const char *s, size_t at) {
	while (at > 0 && ((unsigned char)s[at] & 0xC0) == 0x80) {
		at--;
	}
	return at;
}

#define EDIT_CAP (1u << 20)

/* Replace `del` bytes at `at` by `ins`. */
static void splice(char *s, size_t at, size_t del, const char *ins) {
	size_t len = strlen(s), n = strlen(ins);
	if (len - del + n < EDIT_CAP) {
		memmove(s + at + n, s + at + del, len - at - del + 1);
		memcpy(s + at, ins, n);
	}
}

/* Random edits of random texts, each pushed. What a11y_runs.h promises must
 * hold after each: the text whole; for a change within one line, two runs at
 * most, or three in a text that is one long line; and for one edit of any
 * kind, every run that begins on a later line than the edit ends on is the run
 * it was. */
static int check_run_edits(void) {
	char *s = malloc(EDIT_CAP), *ins = malloc(64 * 1024);
	size_t updates = 0, one_line = 0, most = 0, many = 0;
	const char *wrong = NULL;
	uint32_t seed = 1;
	for (int round = 0; round < 40 && wrong == NULL; round++) {
		struct vitrin_text_runs t = {0};
		bool lines = round % 4 != 3; /* every fourth text is one long line */
		put_words(s, 3000 + rnd(&seed, 60000), lines, &seed);
		if (!vitrin_text_runs_update(&t, s, false)) {
			die("out of memory", "check_run_edits");
		}
		wrong = runs_wrong(&t, s, lines);
		for (int step = 0; step < 150 && wrong == NULL; step++) {
			struct vitrin_text_runs was = copy_runs(&t);
			size_t len = strlen(s), at = whole(s, rnd(&seed, (uint32_t)len + 1));
			uint32_t kind = rnd(&seed, 10);
			ins[0] = '\0';
			size_t del = 0;
			bool in_line = kind < 6;
			if (in_line) { /* type, delete or replace within one line */
				size_t eol = strcspn(s + at, "\n");
				del = rnd(&seed, 3) == 0 ? 0 : rnd(&seed, eol < 90 ? (uint32_t)eol + 1 : 90);
				del = whole(s, at + del) - at;
				if (rnd(&seed, 3) != 0) {
					put_words(ins, 1 + rnd(&seed, 60), false, &seed);
				}
			} else { /* paste, cut, or both */
				del = whole(s, at + rnd(&seed, (uint32_t)(len - at) / (1 + rnd(&seed, 9)) + 1)) - at;
				if (kind < 9) {
					put_words(ins, 1 + rnd(&seed, 12000), true, &seed);
				}
			}
			splice(s, at, del, ins);
			bool twice = kind == 9 && strlen(s) > 0;
			if (twice) { /* a second place, before the same push */
				splice(s, whole(s, rnd(&seed, (uint32_t)strlen(s))), 0, "!");
			}
			if (!vitrin_text_runs_update(&t, s, false)) {
				die("out of memory", "check_run_edits");
			}
			updates++;
			wrong = runs_wrong(&t, s, lines);
			if (was.n > 0 && t.n > 0 && wrong == NULL) {
				size_t changed = runs_changed(&was, &t);
				if (in_line) {
					one_line++;
					most = changed > most ? changed : most;
					many += changed > (lines ? 2 : 3);
				}
				const char *eol = strchr(was.text + at + del, '\n');
				size_t from = eol != NULL ? (size_t)(eol - was.text) + 1 : was.len, off = 0;
				for (size_t i = 0; i < was.n && !twice; off += was.runs[i++].len) {
					size_t back = was.n - i; /* its place from the end */
					if (off >= from && (back > t.n || memcmp(&t.runs[t.n - back],
							&was.runs[i], sizeof(was.runs[i])) != 0)) {
						wrong = "an edit changed a run after it";
					}
				}
			}
			vitrin_text_runs_clear(&was);
		}
		vitrin_text_runs_clear(&t);
	}
	free(s);
	free(ins);
	if (wrong == NULL && many > 0) {
		wrong = "a change within one line changed more runs than it may";
	}
	if (wrong != NULL) {
		fprintf(stderr, "FAIL: %s (update %zu; %zu runs changed at most)\n", wrong, updates, most);
		return 1;
	}
	printf("ok: %zu random edits keep the runs whole and in place; %zu within one line change "
	       "at most %zu runs\n", updates, one_line, most);
	return 0;
}

/* A document typed at its end, a letter a push, and a log that grows at its
 * top, a line a push. */
static int check_growing(void) {
	char *s = calloc(1, EDIT_CAP);
	const char *wrong = NULL;
	for (int top = 0; top < 2 && wrong == NULL; top++) {
		struct vitrin_text_runs t = {0};
		s[0] = '\0';
		for (int i = 0; i < 12000 && wrong == NULL; i++) {
			char add[2] = {i % 60 == 59 ? '\n' : (char)('a' + i % 26), '\0'};
			splice(s, top ? 0 : strlen(s), 0, top ? (i % 2 ? "b\n" : "a\n") : add);
			if (!vitrin_text_runs_update(&t, s, false)) {
				die("out of memory", "check_growing");
			}
			wrong = runs_wrong(&t, s, true);
		}
		vitrin_text_runs_clear(&t);
	}
	free(s);
	if (wrong != NULL) {
		return fail(wrong);
	}
	printf("ok: text typed at an end of a document fills runs that begin at lines\n");
	return 0;
}

/* Byte offset of the word after the number on line `i`. */
static size_t line_at(const char *text, int i) {
	const char *p = text;
	for (; i > 0; i--) {
		p = strchr(p, '\n') + 1;
	}
	return (size_t)(p - text) + 6;
}

/* A 437 KB document through the whole encoder, the size the issue names: its
 * runs joined are the text, and so they are after a line of it changed, a line
 * grew, and eight lines far apart grew before one push, which change at most
 * two runs a line. */
static int check_document(void) {
	enum { LINES = 7300 };
	char *text = malloc(LINES * 64 + 64), *end = text;
	for (int i = 0; i < LINES; i++) {
		end += sprintf(end, "%05d The quick brown fox jumps over the lazy dog. \xC3\xA9\xC3\xA7 abc\n", i);
	}
	size_t len = (size_t)(end - text);
	int bad = 0;
	struct vitrin_text_runs t = {0};
	for (int step = 0; step < 4; step++) {
		struct vitrin_text_runs was = copy_runs(&t);
		if (step == 1) {
			memcpy(text + line_at(text, 3500), "Fox", 3); /* one line, past byte 4096 */
		} else if (step == 2) {
			splice(text, line_at(text, 3500), 0, "typed ");
		} else if (step == 3) {
			for (int i = 100; i < LINES; i += 1000) {
				splice(text, line_at(text, i), 0, "every match ");
			}
		}
		struct vitrin_atspi_node n = text_node(text, &t, false);
		size_t bytes = 0, kept = 0, off = VITRIN_TREE_HEADER_LEN;
		uint8_t *p = encode(&n, 1, &bytes, &kept);
		uint32_t runs = 0;
		bool cut = false;
		char *got = read_text(p, &off, &runs, &cut);
		if (strcmp(got, text) != 0 || cut || off != bytes || runs != t.n || rd32(p + 8) != runs + 1) {
			bad += fail("a 437 KB text is not its runs, joined");
		}
		size_t changed = runs_changed(&was, &t), most = step == 3 ? 16 : 2;
		if (step > 0 && (changed == 0 || changed > most)) {
			fprintf(stderr, "FAIL: step %d of the document changed %zu runs, not 1 to %zu\n",
				step, changed, most);
			bad++;
		}
		free(got);
		free(p);
		vitrin_text_runs_clear(&was);
	}
	size_t runs = t.n;
	vitrin_text_runs_clear(&t);
	free(text);
	if (bad == 0) {
		printf("ok: a %zu-byte text is served whole in %zu runs; a changed line changes at most 2\n",
			len, runs);
	}
	return bad;
}

/* A text the payload or the mirror does not hold whole says so, and a long
 * text costs the tree no element. */
static int check_text_cut(void) {
	enum { TEXTS = 20, ELEMENTS = 40000 };
	int bad = 0;
	struct vitrin_text_runs t = {0};
	size_t len = 0, kept = 0;
	uint32_t runs = 0;
	bool cut = false;
	/* The mirror's cut, on a long text and on one a `value` would hold. */
	char *big = malloc((1u << 20) + 1);
	memset(big, 'x', 1u << 20);
	for (int i = 0; i < 2; i++) {
		big[i == 0 ? 10000 : 3] = '\0';
		struct vitrin_atspi_node n = text_node(big, &t, true);
		uint8_t *p = encode(&n, 1, &len, &kept);
		size_t off = VITRIN_TREE_HEADER_LEN;
		char *got = read_text(p, &off, &runs, &cut);
		if (!cut || strcmp(got, big) != 0 || off != len) {
			bad += fail("a text the mirror cut does not say that it goes on");
		}
		free(got);
		free(p);
	}
	vitrin_text_runs_clear(&t);

	/* 20 MiB of text in 20 nodes, then 40,000 elements: every element is
	 * there, the first texts are whole, and every other says it goes on. */
	memset(big, 'x', 1u << 20);
	big[1u << 20] = '\0';
	size_t total = 1 + TEXTS + ELEMENTS;
	struct vitrin_atspi_node *nodes = calloc(total, sizeof(*nodes));
	uint32_t *kids = calloc(total, sizeof(*kids));
	struct vitrin_atspi_node text = text_node(big, &t, false);
	for (size_t i = 1; i < total; i++) {
		kids[i - 1] = (uint32_t)i;
		nodes[i] = i <= TEXTS ? text : (struct vitrin_atspi_node){.role = 43 /* button */};
	}
	nodes[0].role = 23; /* frame */
	nodes[0].kids = kids;
	nodes[0].n_kids = total - 1;
	uint8_t *p = encode(nodes, total, &len, &kept);
	size_t off = VITRIN_TREE_HEADER_LEN, whole_texts = 0, part = 0, records = 1;
	(void)read_rec(p, &off);
	bool ended = false;
	for (int i = 0; i < TEXTS; i++) {
		char *got = read_text(p, &off, &runs, &cut);
		size_t n = strlen(got);
		records += 1 + runs + cut;
		whole_texts += !cut && n == 1u << 20 && !ended;
		part += cut && n < 1u << 20 && strncmp(got, big, n) == 0;
		ended |= cut;
		free(got);
	}
	for (int i = 0; i < ELEMENTS; i++) {
		records += read_rec(p, &off).role == VITRIN_VIEW_NODE_ROLE_BUTTON;
	}
	if (kept != total || len > VITRIN_TREE_MAX_BYTES || off != len || records != rd32(p + 8) ||
			whole_texts < 10 || whole_texts + part != TEXTS) {
		fprintf(stderr, "FAIL: 20 MiB of text: %zu of %zu nodes, %zu bytes, %zu texts whole, %zu cut\n",
			kept, total, len, whole_texts, part);
		bad++;
	}
	free(p);

	/* A field after 17 MiB of other text, and an edit in its first 4096
	 * bytes: the core has to see it, or it would let through an act aimed at
	 * the text before. */
	char *note = malloc(5001);
	memset(note, 'n', 5000);
	note[5000] = '\0';
	struct vitrin_text_runs nt = {0};
	size_t seen = 0, at[] = {0, 2600, 4095};
	uint8_t *before = NULL;
	size_t before_len = 0;
	for (size_t k = 0; k < 4; k++) {
		if (k > 0) {
			note[at[k - 1]] = 'N';
		}
		nodes[18] = text_node(note, &nt, false);
		uint8_t *q = encode(nodes, 19, &len, &kept);
		seen += k > 0 && kept == 19 && (len != before_len || memcmp(q, before, len) != 0);
		free(before);
		before = q;
		before_len = len;
	}
	free(before);
	free(note);
	vitrin_text_runs_clear(&nt);
	if (seen != 3) {
		bad += fail("an edit in the first 4096 bytes of a text is not in a full payload");
	}
	free(nodes);
	free(kids);
	free(big);
	vitrin_text_runs_clear(&t);
	if (bad == 0) {
		printf("ok: a text that is cut says so; 20 MiB of text costs no element (%zu texts whole, "
		       "%zu cut)\n", whole_texts, part);
	}
	return bad;
}

/* ---- rows that are not in the tree (P2.1.12; the schema page's section) ---- */

/* The u32 property `id` of the record at `off`, or -1. */
static int64_t count_of(const uint8_t *p, size_t off, uint32_t id) {
	const uint8_t *q = p + off + 32;
	q += 4 + 4 * rd32(q); /* states */
	q += 4 + 4 * rd32(q); /* children */
	uint32_t n = rd32(q);
	q += 4;
	for (uint32_t i = 0; i < n; i++) {
		if (rd32(q) == id) {
			return rd32(q + 4) == 4 ? (int64_t)rd32(q + 8) : -2;
		}
		q += 8 + rd32(q + 4);
	}
	return -1;
}

enum { LIST = 31, ITEM = 32, TABLE = 55, GROUP = 99, TREE = 65, TREE_ITEM = 91, ROW = 90,
	CELL = 56 };

/* A list of role `role` with `n` rows, each saying `set`, the first of them at
 * place `pos`; and what the payload says of it. */
struct rows_case {
	const char *what;
	uint32_t role, row, n, pos, set, items, n_rows, omitted;
	bool markup;
	int64_t total, first; /* wanted; -1: no such property */
};

static int check_rows(void) {
	static const struct rows_case cases[] = {
		{"20 of 500, from each row (GTK 4.22)", LIST, ITEM, 20, 101, 500, 0, 0, 0, false, 500, 100},
		{"every row, from each row", LIST, ITEM, 20, 1, 20, 0, 0, 0, false, 20, 0},
		{"a list that says nothing", LIST, ITEM, 20, 0, 0, 0, 0, 0, false, -1, -1},
		{"20 of 500, declared by a page", LIST, ITEM, 20, 101, 500, 0, 0, 0, true, 500, 100},
		{"20 of 500, on the list", 98, ITEM, 20, 101, 500, 500, 0, 0, true, 500, 100},
		{"a page that declares nothing", LIST, ITEM, 20, 1, 20, 20, 0, 0, true, -1, -1},
		{"a table's own count", TABLE, ROW, 4, 0, 0, 0, 60, 0, false, 60, -1},
		{"a table of a page, declared", TABLE, ROW, 4, 9, 500, 500, 4, 0, true, 500, 8},
		{"a table of a page, not declared", TABLE, ROW, 4, 1, 4, 4, 4, 0, true, -1, -1},
		{"a total under the rows given", LIST, ITEM, 20, 1, 3, 0, 0, 0, false, -1, 0},
		{"a list still being read", LIST, ITEM, 20, 1, 9000, 0, 0, 8980, false, 9000, 0},
		{"... in a page that declares nothing", LIST, ITEM, 20, 1, 9000, 9000, 0, 8980, true, -1, -1},
	};
	int bad = 0;
	uint32_t kids[64];
	size_t len = 0, kept = 0;
	for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
		const struct rows_case *c = &cases[i];
		struct vitrin_atspi_node nodes[64] = {{.role = c->role, .item_count = c->items,
			.n_rows = c->n_rows, .omitted = c->omitted, .markup = c->markup, .kids = kids,
			.n_kids = c->n}};
		for (uint32_t k = 0; k < c->n; k++) {
			kids[k] = k + 1;
			nodes[k + 1] = (struct vitrin_atspi_node){.role = c->row, .set_size = c->set,
				.pos_in_set = c->pos > 0 ? c->pos + k : 0, .markup = c->markup};
		}
		uint8_t *p = encode(nodes, c->n + 1, &len, &kept);
		bool table = c->role == TABLE;
		size_t row = VITRIN_TREE_HEADER_LEN;
		(void)read_rec(p, &row);
		int64_t total = count_of(p, VITRIN_TREE_HEADER_LEN,
			table ? VITRIN_VIEW_NODE_PROPERTY_ROW_COUNT : VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET);
		int64_t other = count_of(p, VITRIN_TREE_HEADER_LEN,
			table ? VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET : VITRIN_VIEW_NODE_PROPERTY_ROW_COUNT);
		int64_t first = count_of(p, row, VITRIN_VIEW_NODE_PROPERTY_POSITION_IN_SET);
		int64_t left = count_of(p, VITRIN_TREE_HEADER_LEN, VITRIN_VIEW_NODE_PROPERTY_CHILDREN_OMITTED);
		if (total != c->total || first != c->first || other != -1 ||
				left != (c->omitted > 0 ? (int64_t)c->omitted : -1)) {
			fprintf(stderr, "FAIL: %s: total %" PRId64 " (want %" PRId64 "), first row at %" PRId64
				" (want %" PRId64 "), %" PRId64 " omitted\n", c->what, total, c->total, first,
				c->first, left);
			bad++;
		}
		free(p);
	}

	/* Groups number their own rows: 2 and 2 of 4 are four rows, and four is
	 * no total of theirs. And a tree's row has rows of its own. */
	static const uint32_t two[] = {1, 4}, a[] = {2, 3}, b[] = {5, 6};
	struct vitrin_atspi_node groups[] = {
		{.role = LIST, .kids = two, .n_kids = 2},
		{.role = GROUP, .kids = a, .n_kids = 2},
		{.role = ITEM, .set_size = 2, .pos_in_set = 1}, {.role = ITEM, .set_size = 2},
		{.role = GROUP, .kids = b, .n_kids = 2},
		{.role = ITEM, .set_size = 4}, {.role = ITEM, .set_size = 4},
	};
	uint8_t *p = encode(groups, 7, &len, &kept);
	if (count_of(p, VITRIN_TREE_HEADER_LEN, VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET) != -1) {
		bad += fail("two groups' own sizes are taken for the list's");
	}
	size_t first_row = VITRIN_TREE_HEADER_LEN;
	(void)read_rec(p, &first_row);
	(void)read_rec(p, &first_row);
	if (count_of(p, first_row, VITRIN_VIEW_NODE_PROPERTY_POSITION_IN_SET) != -1) {
		bad += fail("a place in a group is taken for one in the list");
	}
	free(p);
	static const uint32_t row[] = {1}, cell[] = {2};
	struct vitrin_atspi_node table[] = {
		{.role = TABLE, .kids = row, .n_kids = 1},
		{.role = ROW, .item_count = 7, .markup = true, .kids = cell, .n_kids = 1},
		{.role = CELL, .markup = true},
	};
	p = encode(table, 3, &len, &kept);
	size_t at_row = VITRIN_TREE_HEADER_LEN;
	(void)read_rec(p, &at_row);
	if (count_of(p, at_row, VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET) != -1) {
		bad += fail("the number of a table row's cells is taken for rows of its own");
	}
	free(p);
	static const uint32_t top[] = {1}, in[] = {2}, under[] = {3, 4};
	struct vitrin_atspi_node tree[] = {
		{.role = TREE, .kids = top, .n_kids = 1},
		{.role = TREE_ITEM, .set_size = 1, .kids = in, .n_kids = 1},
		{.role = GROUP, .kids = under, .n_kids = 2},
		{.role = TREE_ITEM, .set_size = 9}, {.role = TREE_ITEM, .set_size = 9},
	};
	p = encode(tree, 5, &len, &kept);
	size_t item = VITRIN_TREE_HEADER_LEN;
	(void)read_rec(p, &item);
	if (count_of(p, VITRIN_TREE_HEADER_LEN, VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET) != 1 ||
			count_of(p, item, VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET) != 9) {
		bad += fail("a tree's own rows and a row's rows are not counted apart");
	}
	free(p);

	/* The payload's own cut, by nodes and then by bytes: the list, two levels
	 * down, says how many of its rows went, and nothing else says anything. */
	for (int heavy = 0; heavy < 2; heavy++) {
		size_t n = VITRIN_TREE_MAX_NODES + 500;
		struct vitrin_atspi_node *big = calloc(n, sizeof(*big));
		uint32_t *ids = calloc(n, sizeof(*ids));
		char *name = malloc(VITRIN_TREE_MAX_STRING + 1);
		memset(name, 'n', VITRIN_TREE_MAX_STRING);
		name[VITRIN_TREE_MAX_STRING] = '\0';
		for (size_t i = 0; i < n; i++) {
			ids[i] = (uint32_t)i;
			big[i] = (struct vitrin_atspi_node){.role = i < 2 ? 39 : i == 2 ? LIST : ITEM,
				.name = heavy ? name : NULL};
		}
		big[0].kids = &ids[1];
		big[1].kids = &ids[2];
		big[0].n_kids = big[1].n_kids = 1;
		big[2].kids = &ids[3];
		big[2].n_kids = n - 3;
		p = encode(big, n, &len, &kept);
		size_t off = VITRIN_TREE_HEADER_LEN, marks = 0;
		int64_t left = -1;
		for (size_t i = 0; i < kept; i++) {
			int64_t v = count_of(p, off, VITRIN_VIEW_NODE_PROPERTY_CHILDREN_OMITTED);
			marks += v != -1;
			left = i == 2 ? v : left;
			(void)read_rec(p, &off);
		}
		if (kept >= n || marks != 1 || left != (int64_t)(n - kept) || off != len ||
				len > VITRIN_TREE_MAX_BYTES || (!heavy && kept != VITRIN_TREE_MAX_NODES)) {
			fprintf(stderr, "FAIL: a list cut at %zu of %zu nodes (%zu bytes) has %zu marks, "
				"its own %" PRId64 "\n", kept, n, len, marks, left);
			bad++;
		}
		free(p);
		free(name);
		free(ids);
		free(big);
	}
	if (bad == 0) {
		printf("ok: a list's total is the app's word and never a count of its rows; a cut tree "
		       "says where\n");
	}
	return bad;
}

static int cmp_str(const void *a, const void *b) {
	return strcmp(*(char *const *)a, *(char *const *)b);
}

static int check_dir(const char *dir) {
	bool regen = getenv("VITRIN_REGEN_GOLDEN") != NULL &&
		     strcmp(getenv("VITRIN_REGEN_GOLDEN"), "1") == 0;
	int bad = check_worked_examples() + check_edges() + check_bounds() + check_alerts() +
		  check_two_runs() + check_run_edits() + check_growing() + check_document() + check_text_cut() +
		  check_rows();
	DIR *d = opendir(dir);
	if (d == NULL) {
		die("cannot open the fixture directory", dir);
	}
	char **names = NULL;
	size_t n = 0;
	struct dirent *e;
	while ((e = readdir(d)) != NULL) {
		size_t k = strlen(e->d_name);
		if (k > 6 && strcmp(e->d_name + k - 6, ".atspi") == 0) {
			names = realloc(names, (n + 1) * sizeof(*names));
			names[n++] = strndup(e->d_name, k - 6);
		}
	}
	closedir(d);
	qsort(names, n, sizeof(*names), cmp_str);
	if (n == 0) {
		fprintf(stderr, "FAIL: no .atspi fixture in %s\n", dir);
		bad++;
	}
	for (size_t i = 0; i < n; i++) {
		char *dump = NULL, *gold = NULL;
		if (asprintf(&dump, "%s/%s.atspi", dir, names[i]) < 0 ||
				asprintf(&gold, "%s/%s.vtree", dir, names[i]) < 0) {
			die("out of memory", names[i]);
		}
		uint8_t *got = NULL, *want = NULL;
		size_t got_len = 0, want_len = 0;
		if (!normalize_file(dump, &got, &got_len)) {
			die("out of memory normalizing", dump);
		}
		if (regen) {
			write_file(gold, got, got_len);
		}
		if (!read_file(gold, &want, &want_len)) {
			fprintf(stderr, "FAIL: %s: no expected tree %s (bless it: cargo xtask bless)\n",
				names[i], gold);
			bad++;
		} else if (want_len != got_len || memcmp(want, got, got_len) != 0) {
			size_t at = 0;
			while (at < got_len && at < want_len && got[at] == want[at]) {
				at++;
			}
			fprintf(stderr,
				"FAIL: %s: normalizes to %zu bytes, expected %zu; first difference at "
				"byte %zu\n",
				names[i], got_len, want_len, at);
			bad++;
		} else {
			uint32_t count = (uint32_t)got[8] | (uint32_t)got[9] << 8 |
					 (uint32_t)got[10] << 16 | (uint32_t)got[11] << 24;
			printf("ok: %s normalizes byte-identically (%zu bytes, %u nodes)%s\n", names[i],
				got_len, count, regen ? " [regenerated]" : "");
		}
		free(got);
		free(want);
		free(dump);
		free(gold);
		free(names[i]);
	}
	free(names);
	return bad == 0 ? 0 : 1;
}

int main(int argc, char **argv) {
	if (argc == 3 && strcmp(argv[1], "--check") == 0) {
		return check_dir(argv[2]);
	}
	if (argc == 3) {
		uint8_t *p = NULL;
		size_t len = 0;
		if (!normalize_file(argv[1], &p, &len)) {
			die("out of memory", argv[1]);
		}
		write_file(argv[2], p, len);
		free(p);
		return 0;
	}
	fprintf(stderr, "usage: a11y-normalize DUMP OUT | a11y-normalize --check DIR\n");
	return 2;
}
