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
 *                                  checks the two worked examples of
 *                                  docs/protocol/12-semantic-nodes.md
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
	}
	size_t kept = 0;
	bool ok = vitrin_a11y_serialize(nodes, n + off, payload, len, &kept);
	for (size_t i = 0; i < n; i++) {
		free(v[i].key);
		free(v[i].src);
		free(v[i].name);
		free(v[i].desc);
		free(v[i].text);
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

static int cmp_str(const void *a, const void *b) {
	return strcmp(*(char *const *)a, *(char *const *)b);
}

static int check_dir(const char *dir) {
	bool regen = getenv("VITRIN_REGEN_GOLDEN") != NULL &&
		     strcmp(getenv("VITRIN_REGEN_GOLDEN"), "1") == 0;
	int bad = check_worked_examples() + check_edges() + check_bounds();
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
