/* semantic.c -- `vitrin_semantic_manager_v1`, served: an app's own semantic
 * tree, checked and relayed upstream as `push_tree` (P2.5.2). See
 * semantic.h for the design and docs/protocol/15-vitrin-semantic-v1.md for
 * the contract.
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * Three parts, in the order a tree meets them:
 *
 *   check     the payload against the core reader's rules and set_tree's
 *   hold      double-buffered per wl_surface, through wlr_surface_synced
 *   relay     the front toplevel's current tree, unless it is unchanged
 *
 * and a fourth beside them, for the rows an app has not drawn (P2.5.7):
 *
 *   ask       the core's request_rows, put to the front toplevel's app, and
 *             the one answer each of them is owed
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include <wayland-server-core.h>

#include <wlr/types/wlr_compositor.h>
#include <wlr/util/addon.h>
#include <wlr/util/log.h>

#include "a11y_norm.h" /* the payload's bounds, VITRIN_TREE_MAX_* */
#include "ledger.h"
#include "semantic.h"
#include "server.h"
#include "upstream.h"
#include "vitrin-protocol.h"
#include "vitrin-semantic-v1-protocol.h"

#define SEMANTIC_VERSION 2

/* What an interface version adds, by the version that added it. */
#define ROW_PROPERTIES_SINCE VITRIN_SEMANTIC_SURFACE_V1_SET_ROWS_SINCE_VERSION

/* How many asks one object has open at most (the XML, rows_requested). */
#define MAX_OPEN_ASKS 16

/* At most 64 properties a node (docs/protocol/12-semantic-nodes.md); the
 * other bounds come from a11y_norm.h, which the bridge's encoder obeys. */
/* The page's bound on a whole tree's properties, eight a node, needs no check
 * here: check_body lets a node have only the eight an app may set. */
#define VITRIN_TREE_MAX_PROPERTIES 64u
#define TREE_HAS_BOUNDS 1u

/* The format enums are one vocabulary, so `format` is relayed unchanged. */
_Static_assert((uint32_t)VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1 ==
		(uint32_t)VITRIN_VIEW_TREE_FORMAT_CANONICAL_V1,
	"vitrin-semantic-v1's format must be vitrin_view.tree_format's value");

/* The empty tree: what the surface relays when it stops describing itself
 * and nothing else describes it. 12-semantic-nodes.md, "the empty tree". */
static const uint8_t empty_tree[VITRIN_TREE_HEADER_LEN] = {
	'V', 'T', 'R', 'E', 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
};

/* ==== check ========================================================== */

const char *vitrin_semantic_check_name(enum vitrin_semantic_check c) {
	switch (c) {
	case VITRIN_SEMANTIC_OK: return "ok";
	case VITRIN_SEMANTIC_TOO_LARGE: return "too_large";
	case VITRIN_SEMANTIC_TRUNCATED: return "truncated";
	case VITRIN_SEMANTIC_BAD_MAGIC: return "bad_magic";
	case VITRIN_SEMANTIC_BAD_FORMAT: return "bad_format";
	case VITRIN_SEMANTIC_TOO_MANY_NODES: return "too_many_nodes";
	case VITRIN_SEMANTIC_ID_ORDER: return "id_order";
	case VITRIN_SEMANTIC_LENGTH: return "record_length";
	case VITRIN_SEMANTIC_TRAILING: return "trailing_bytes";
	case VITRIN_SEMANTIC_BAD_ROLE: return "bad_role";
	case VITRIN_SEMANTIC_RECORD_FLAGS: return "record_flags";
	case VITRIN_SEMANTIC_BAD_STATES: return "bad_states";
	case VITRIN_SEMANTIC_SYNTHETIC: return "synthetic_state";
	case VITRIN_SEMANTIC_BAD_PROPERTIES: return "bad_properties";
	case VITRIN_SEMANTIC_PROPERTY: return "property_not_allowed";
	case VITRIN_SEMANTIC_DUPLICATE_KEY: return "duplicate_source_key";
	case VITRIN_SEMANTIC_ROOT: return "root";
	case VITRIN_SEMANTIC_DANGLING: return "dangling_child";
	case VITRIN_SEMANTIC_PARENTAGE: return "parentage";
	case VITRIN_SEMANTIC_UNREACHABLE: return "unreachable";
	case VITRIN_SEMANTIC_NO_MEMORY: return "no_memory";
	case VITRIN_SEMANTIC_ROWS_CONTAINER: return "rows_wrong_container";
	case VITRIN_SEMANTIC_ROWS_BOUNDS: return "rows_with_bounds";
	case VITRIN_SEMANTIC_ROWS_TOO_MANY: return "rows_too_many";
	case VITRIN_SEMANTIC_ROWS_ROLE: return "rows_not_a_row";
	case VITRIN_SEMANTIC_ROWS_POSITION: return "rows_position";
	}
	return "unknown";
}

uint64_t vitrin_semantic_digest(const uint8_t *p, size_t len) {
	uint64_t h = 0xcbf29ce484222325ull;
	for (size_t i = 0; i < len; i++) {
		h ^= p[i];
		h *= 0x100000001b3ull;
	}
	return h;
}

struct rd {
	const uint8_t *p;
	size_t len, at;
};

static bool rd_u32(struct rd *r, uint32_t *v) {
	if (r->len - r->at < 4) {
		return false;
	}
	const uint8_t *b = r->p + r->at;
	*v = (uint32_t)b[0] | (uint32_t)b[1] << 8 | (uint32_t)b[2] << 16 | (uint32_t)b[3] << 24;
	r->at += 4;
	return true;
}

/* `n` more u32s fit in what is left: a count that does not is refused
 * before anything is sized by it, as the core's reader does. */
static bool rd_fits_u32s(const struct rd *r, uint32_t n) {
	return (uint64_t)n <= (r->len - r->at) / 4;
}

/* Valid UTF-8 (RFC 3629: no overlong forms, no surrogates, nothing above
 * U+10FFFF) with no NUL, which is what the core's `str::from_utf8` plus its
 * NUL check accept. */
static bool valid_text(const uint8_t *s, size_t n) {
	size_t i = 0;
	while (i < n) {
		uint8_t c = s[i];
		if (c == 0) {
			return false;
		}
		if (c < 0x80) {
			i++;
			continue;
		}
		size_t k;
		uint32_t cp;
		if (c >= 0xc2 && c <= 0xdf) {
			k = 2;
			cp = c & 0x1f;
		} else if (c >= 0xe0 && c <= 0xef) {
			k = 3;
			cp = c & 0x0f;
		} else if (c >= 0xf0 && c <= 0xf4) {
			k = 4;
			cp = c & 0x07;
		} else {
			return false;
		}
		if (n - i < k) {
			return false;
		}
		for (size_t j = 1; j < k; j++) {
			if ((s[i + j] & 0xc0) != 0x80) {
				return false;
			}
			cp = cp << 6 | (s[i + j] & 0x3f);
		}
		if ((k == 3 && cp < 0x800) || (k == 4 && (cp < 0x10000 || cp > 0x10ffff)) ||
				(cp >= 0xd800 && cp <= 0xdfff)) {
			return false;
		}
		i += k;
	}
	return true;
}

/* One node's place in the payload, kept from the first pass for the shape
 * checks: its id, where its child list starts and how long it is, and its
 * source_key if it has one. The rest is what the check of an app's rows
 * asks of a node. */
struct node_ref {
	uint32_t id;
	uint32_t kids_at, n_kids;
	uint32_t key_at, key_len; /* key_len 0: no source_key */
	uint32_t role;
	uint32_t position; /* position_in_set, if has_position */
	bool has_position, has_bounds;
};

/* A payload that passed: a record per node, in the payload's order. */
struct tree_refs {
	struct node_ref *nodes;
	uint32_t n, root;
};

static int cmp_key(const void *a, const void *b, void *ctx) {
	const struct node_ref *x = a, *y = b;
	const uint8_t *p = ctx;
	if (x->key_len != y->key_len) {
		return x->key_len < y->key_len ? -1 : 1;
	}
	return memcmp(p + x->key_at, p + y->key_at, x->key_len);
}

/* The index of the record with `id`, or -1. Ids are strictly ascending, which
 * the first pass established before this is called. */
static long find_id(const struct node_ref *refs, uint32_t n, uint32_t id) {
	uint32_t lo = 0, hi = n;
	while (lo < hi) {
		uint32_t mid = lo + (hi - lo) / 2;
		if (refs[mid].id < id) {
			lo = mid + 1;
		} else {
			hi = mid;
		}
	}
	return lo < n && refs[lo].id == id ? (long)lo : -1;
}

static uint32_t le32_at(const uint8_t *p, size_t at) {
	return (uint32_t)p[at] | (uint32_t)p[at + 1] << 8 | (uint32_t)p[at + 2] << 16 |
		(uint32_t)p[at + 3] << 24;
}

/* One record's body after its id: role, bounds, states, children,
 * properties. `version` is the object's, which says what properties an app
 * may set. */
static enum vitrin_semantic_check check_body(struct rd *r, uint32_t version,
		struct node_ref *ref) {
	uint32_t role, flags, x, y, w, h, n;
	if (!rd_u32(r, &role)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (!vitrin_view_node_role_is_valid(role)) {
		return VITRIN_SEMANTIC_BAD_ROLE;
	}
	if (!rd_u32(r, &flags) || !rd_u32(r, &x) || !rd_u32(r, &y) || !rd_u32(r, &w) ||
			!rd_u32(r, &h)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (flags != TREE_HAS_BOUNDS && !(flags == 0 && x == 0 && y == 0 && w == 0 && h == 0)) {
		return VITRIN_SEMANTIC_RECORD_FLAGS;
	}
	ref->role = role;
	ref->has_bounds = flags == TREE_HAS_BOUNDS;

	if (!rd_u32(r, &n)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (!rd_fits_u32s(r, n)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (n > VITRIN_TREE_MAX_STATES) {
		return VITRIN_SEMANTIC_BAD_STATES;
	}
	uint32_t prev = 0;
	for (uint32_t i = 0; i < n; i++) {
		uint32_t st;
		rd_u32(r, &st);
		if ((i > 0 && st <= prev) || !vitrin_view_node_state_is_valid(st)) {
			return VITRIN_SEMANTIC_BAD_STATES;
		}
		if (st == VITRIN_VIEW_NODE_STATE_SYNTHETIC) {
			return VITRIN_SEMANTIC_SYNTHETIC;
		}
		prev = st;
	}

	if (!rd_u32(r, &n)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (!rd_fits_u32s(r, n)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	ref->kids_at = (uint32_t)r->at;
	ref->n_kids = n;
	r->at += (size_t)n * 4;

	if (!rd_u32(r, &n)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (n > VITRIN_TREE_MAX_PROPERTIES) {
		return VITRIN_SEMANTIC_BAD_PROPERTIES;
	}
	for (uint32_t i = 0; i < n; i++) {
		uint32_t id, len;
		if (!rd_u32(r, &id) || !rd_u32(r, &len) || r->len - r->at < len) {
			return VITRIN_SEMANTIC_TRUNCATED;
		}
		if (i > 0 && id <= prev) {
			return VITRIN_SEMANTIC_BAD_PROPERTIES;
		}
		prev = id;
		const uint8_t *v = r->p + r->at;
		switch (id) {
		case VITRIN_VIEW_NODE_PROPERTY_NAME:
		case VITRIN_VIEW_NODE_PROPERTY_DESCRIPTION:
		case VITRIN_VIEW_NODE_PROPERTY_VALUE:
			if (len > VITRIN_TREE_MAX_STRING || !valid_text(v, len)) {
				return VITRIN_SEMANTIC_BAD_PROPERTIES;
			}
			break;
		case VITRIN_VIEW_NODE_PROPERTY_SOURCE_KEY:
			if (len < 1 || len > VITRIN_TREE_MAX_SOURCE_KEY) {
				return VITRIN_SEMANTIC_BAD_PROPERTIES;
			}
			ref->key_at = (uint32_t)r->at;
			ref->key_len = len;
			break;
		case VITRIN_VIEW_NODE_PROPERTY_POSITION_IN_SET:
		case VITRIN_VIEW_NODE_PROPERTY_SIZE_OF_SET:
		case VITRIN_VIEW_NODE_PROPERTY_ROW_COUNT:
		case VITRIN_VIEW_NODE_PROPERTY_CHILDREN_OMITTED:
			if (version < ROW_PROPERTIES_SINCE) {
				return VITRIN_SEMANTIC_PROPERTY;
			}
			/* A node that leaves nothing out does not say so (the payload
			 * page), and the core's reader refuses one that does. */
			if (len != 4 || (id == VITRIN_VIEW_NODE_PROPERTY_CHILDREN_OMITTED &&
					le32_at(v, 0) == 0)) {
				return VITRIN_SEMANTIC_BAD_PROPERTIES;
			}
			if (id == VITRIN_VIEW_NODE_PROPERTY_POSITION_IN_SET) {
				ref->position = le32_at(v, 0);
				ref->has_position = true;
			}
			break;
		default:
			/* confidence, and every id this version does not allocate:
			 * set_tree's rule 1. */
			return VITRIN_SEMANTIC_PROPERTY;
		}
		r->at += len;
	}
	return VITRIN_SEMANTIC_OK;
}

/* Rules 3 and 4 of the payload page: one root, every other node a child
 * exactly once, all of it reachable from the root. */
static enum vitrin_semantic_check check_shape(const uint8_t *p, const struct node_ref *refs,
		uint32_t n, uint32_t root) {
	if (n == 0) {
		return root == 0 ? VITRIN_SEMANTIC_OK : VITRIN_SEMANTIC_ROOT;
	}
	long root_idx = find_id(refs, n, root);
	if (root_idx < 0) {
		return VITRIN_SEMANTIC_ROOT;
	}
	uint8_t *parented = calloc(n, 1);
	uint32_t *stack = calloc(n, sizeof(*stack));
	enum vitrin_semantic_check out = VITRIN_SEMANTIC_OK;
	if (parented == NULL || stack == NULL) {
		out = VITRIN_SEMANTIC_NO_MEMORY;
		goto done;
	}
	for (uint32_t i = 0; i < n && out == VITRIN_SEMANTIC_OK; i++) {
		for (uint32_t k = 0; k < refs[i].n_kids; k++) {
			uint32_t child = le32_at(p, refs[i].kids_at + (size_t)k * 4);
			long c = find_id(refs, n, child);
			if (c < 0) {
				out = VITRIN_SEMANTIC_DANGLING;
				break;
			}
			if (c == root_idx) {
				out = VITRIN_SEMANTIC_ROOT;
				break;
			}
			if (parented[c]) {
				out = VITRIN_SEMANTIC_PARENTAGE;
				break;
			}
			parented[c] = 1;
		}
	}
	for (uint32_t i = 0; i < n && out == VITRIN_SEMANTIC_OK; i++) {
		if ((long)i != root_idx && !parented[i]) {
			out = VITRIN_SEMANTIC_PARENTAGE;
		}
	}
	if (out == VITRIN_SEMANTIC_OK) {
		/* Every node but the root has exactly one parent, so each is pushed
		 * at most once and the stack never outgrows `n`; a node not reached
		 * is in a cycle cut off from the root. */
		uint32_t top = 0, seen = 0;
		stack[top++] = (uint32_t)root_idx;
		while (top > 0) {
			uint32_t i = stack[--top];
			seen++;
			for (uint32_t k = 0; k < refs[i].n_kids; k++) {
				uint32_t child = le32_at(p, refs[i].kids_at + (size_t)k * 4);
				stack[top++] = (uint32_t)find_id(refs, n, child);
			}
		}
		if (seen != n) {
			out = VITRIN_SEMANTIC_UNREACHABLE;
		}
	}
done:
	free(parented);
	free(stack);
	return out;
}

/* No two records carry the same source_key (set_tree's rule 2). */
static enum vitrin_semantic_check check_keys(const uint8_t *p, const struct node_ref *refs,
		uint32_t n) {
	uint32_t keyed = 0;
	for (uint32_t i = 0; i < n; i++) {
		keyed += refs[i].key_len > 0;
	}
	if (keyed < 2) {
		return VITRIN_SEMANTIC_OK;
	}
	struct node_ref *keys = malloc((size_t)keyed * sizeof(*keys));
	if (keys == NULL) {
		return VITRIN_SEMANTIC_NO_MEMORY;
	}
	uint32_t k = 0;
	for (uint32_t i = 0; i < n; i++) {
		if (refs[i].key_len > 0) {
			keys[k++] = refs[i];
		}
	}
	qsort_r(keys, keyed, sizeof(*keys), cmp_key, (void *)p);
	enum vitrin_semantic_check out = VITRIN_SEMANTIC_OK;
	for (uint32_t i = 1; i < keyed; i++) {
		if (cmp_key(&keys[i - 1], &keys[i], (void *)p) == 0) {
			out = VITRIN_SEMANTIC_DUPLICATE_KEY;
			break;
		}
	}
	free(keys);
	return out;
}

/* The whole check of a payload. `out->nodes` is the caller's to free,
 * whatever this returns. */
static enum vitrin_semantic_check check_tree(const uint8_t *p, size_t len, uint32_t version,
		struct tree_refs *tree) {
	*tree = (struct tree_refs){0};
	if (len > VITRIN_TREE_MAX_BYTES) {
		return VITRIN_SEMANTIC_TOO_LARGE;
	}
	struct rd r = {.p = p, .len = len, .at = 0};
	if (len < 4) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (memcmp(p, "VTRE", 4) != 0) {
		return VITRIN_SEMANTIC_BAD_MAGIC;
	}
	r.at = 4;
	uint32_t format, n, root;
	if (!rd_u32(&r, &format)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (format != VITRIN_VIEW_TREE_FORMAT_CANONICAL_V1) {
		return VITRIN_SEMANTIC_BAD_FORMAT;
	}
	if (!rd_u32(&r, &n)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	if (n > VITRIN_TREE_MAX_NODES) {
		return VITRIN_SEMANTIC_TOO_MANY_NODES;
	}
	if (!rd_u32(&r, &root)) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}
	/* The smallest record is 44 bytes, so a count the payload cannot hold is
	 * refused before anything is sized by it. */
	if ((uint64_t)n * 44 > len - r.at) {
		return VITRIN_SEMANTIC_TRUNCATED;
	}

	struct node_ref *refs = n > 0 ? calloc(n, sizeof(*refs)) : NULL;
	if (n > 0 && refs == NULL) {
		return VITRIN_SEMANTIC_NO_MEMORY;
	}
	*tree = (struct tree_refs){.nodes = refs, .n = n, .root = root};
	enum vitrin_semantic_check out = VITRIN_SEMANTIC_OK;
	uint32_t last = 0;
	for (uint32_t i = 0; i < n && out == VITRIN_SEMANTIC_OK; i++) {
		uint32_t record_len, id;
		if (!rd_u32(&r, &record_len)) {
			out = VITRIN_SEMANTIC_TRUNCATED;
			break;
		}
		size_t start = r.at;
		if (!rd_u32(&r, &id)) {
			out = VITRIN_SEMANTIC_TRUNCATED;
			break;
		}
		if (id <= last) {
			out = VITRIN_SEMANTIC_ID_ORDER;
			break;
		}
		last = id;
		refs[i].id = id;
		out = check_body(&r, version, &refs[i]);
		if (out == VITRIN_SEMANTIC_OK && r.at - start != record_len) {
			out = VITRIN_SEMANTIC_LENGTH;
		}
	}
	if (out == VITRIN_SEMANTIC_OK && r.at != len) {
		out = VITRIN_SEMANTIC_TRAILING;
	}
	if (out == VITRIN_SEMANTIC_OK) {
		out = check_shape(p, refs, n, root);
	}
	if (out == VITRIN_SEMANTIC_OK) {
		out = check_keys(p, refs, n);
	}
	return out;
}

enum vitrin_semantic_check vitrin_semantic_check_payload(const uint8_t *p, size_t len,
		uint32_t version, uint32_t *nodes) {
	struct tree_refs tree;
	enum vitrin_semantic_check out = check_tree(p, len, version, &tree);
	free(tree.nodes);
	if (out == VITRIN_SEMANTIC_OK && nodes != NULL) {
		*nodes = tree.n;
	}
	return out;
}

/* The roles a row has (docs/protocol/12-semantic-nodes.md). */
static bool is_row(uint32_t role) {
	return role == VITRIN_VIEW_NODE_ROLE_ROW || role == VITRIN_VIEW_NODE_ROLE_LIST_ITEM ||
		role == VITRIN_VIEW_NODE_ROLE_LIST_BOX_OPTION ||
		role == VITRIN_VIEW_NODE_ROLE_TREE_ITEM;
}

/* What makes a tree that is not empty the rows that were asked for (the XML,
 * set_rows; the core holds an answer to the same rules, and closes the shim's
 * connection for one that breaks them). */
static enum vitrin_semantic_check check_is_rows(const uint8_t *p, const struct tree_refs *tree,
		const struct vitrin_rows_range *asked) {
	/* check_tree found the root and every child, so find_id does. */
	const struct node_ref *root = &tree->nodes[find_id(tree->nodes, tree->n, tree->root)];
	if (root->key_len != asked->key_len ||
			memcmp(p + root->key_at, asked->key, asked->key_len) != 0) {
		return VITRIN_SEMANTIC_ROWS_CONTAINER;
	}
	for (uint32_t i = 0; i < tree->n; i++) {
		if (tree->nodes[i].has_bounds) {
			return VITRIN_SEMANTIC_ROWS_BOUNDS;
		}
	}
	if (root->n_kids > asked->count) {
		return VITRIN_SEMANTIC_ROWS_TOO_MANY;
	}
	for (uint32_t k = 0; k < root->n_kids; k++) {
		uint32_t child = le32_at(p, root->kids_at + (size_t)k * 4);
		const struct node_ref *row = &tree->nodes[find_id(tree->nodes, tree->n, child)];
		if (!is_row(row->role)) {
			return VITRIN_SEMANTIC_ROWS_ROLE;
		}
		if (!row->has_position || row->position != asked->first + k) {
			return VITRIN_SEMANTIC_ROWS_POSITION;
		}
	}
	return VITRIN_SEMANTIC_OK;
}

enum vitrin_semantic_check vitrin_semantic_check_rows(const uint8_t *p, size_t len,
		uint32_t version, const struct vitrin_rows_range *asked, uint32_t *nodes) {
	struct tree_refs tree;
	enum vitrin_semantic_check out = check_tree(p, len, version, &tree);
	if (out == VITRIN_SEMANTIC_OK && tree.n > 0) {
		out = check_is_rows(p, &tree, asked);
	}
	free(tree.nodes);
	if (out == VITRIN_SEMANTIC_OK) {
		*nodes = tree.n;
	}
	return out;
}

/* ==== hold =========================================================== */

/* One tree state of a surface: pending, cached or current. */
struct tree_state {
	/* Pending: set_tree or destroy since the last commit. Current: the
	 * commit just applied changed the tree (consumed by `synced_commit`). */
	bool changed;
	/* The surface describes itself: a set_tree was the last change, not a
	 * destroy. */
	bool native;
	uint8_t *bytes; /* NULL: no tree */
	uint32_t len, nodes;
	uint64_t digest;
};

/* One rows_requested the app has not answered. */
struct rows_ask {
	bool open;
	/* The core still waits for this one. Not once the shim has declined it,
	 * which leaves the app's answer to come and to be dropped. */
	bool owed;
	uint32_t serial; /* the core's, carried through */
	struct vitrin_rows_range range;
};

/* One wl_surface that has, or had, a vitrin_semantic_surface_v1. Lives as
 * long as the wl_surface, not as long as the object: a destroyed object's
 * surface still owes the commit that clears its tree, and a second
 * get_semantic_surface on the surface takes the record over. */
struct semantic_surface {
	struct vitrin_shim *shim;
	struct wl_resource *resource; /* NULL while the surface has no object */
	struct wlr_surface *surface;
	struct wlr_addon addon;
	struct wlr_surface_synced synced;
	struct tree_state pending, current;
	struct rows_ask *asks; /* MAX_OPEN_ASKS of them, or NULL: never asked */
};

static const struct vitrin_semantic_surface_v1_interface surface_impl;
static const struct wlr_addon_interface surface_addon_impl;

static void state_finish(void *data) {
	struct tree_state *st = data;
	free(st->bytes);
	st->bytes = NULL;
}

/* Called for pending -> cached, cached -> current and pending -> current. A
 * state with no change since it was made moves nothing, so a commit with no
 * set_tree keeps the tree it had. */
static void state_move(void *dst_data, void *src_data) {
	struct tree_state *dst = dst_data, *src = src_data;
	if (!src->changed) {
		return;
	}
	free(dst->bytes);
	*dst = *src;
	src->bytes = NULL;
	src->changed = false;
}

static void synced_commit(struct wlr_surface_synced *synced);

static const struct wlr_surface_synced_impl synced_impl = {
	.state_size = sizeof(struct tree_state),
	.finish_state = state_finish,
	.move_state = state_move,
	.commit = synced_commit,
};

static struct semantic_surface *record_for(struct wlr_surface *surface) {
	if (surface == NULL) {
		return NULL;
	}
	struct wlr_addon *addon = wlr_addon_find(&surface->addons, NULL, &surface_addon_impl);
	struct semantic_surface *rec = NULL;
	return addon != NULL ? wl_container_of(addon, rec, addon) : NULL;
}

static void drop_asks(struct semantic_surface *rec, const char *why);
static void orphan(struct wl_resource *resource, struct vitrin_shim *s);

static void record_destroy(struct semantic_surface *rec) {
	if (rec->resource != NULL) {
		orphan(rec->resource, rec->shim);
	}
	drop_asks(rec, "surface_destroyed");
	struct vitrin_semantic *m = &rec->shim->semantic;
	m->staged = m->staged == rec ? NULL : m->staged;
	m->served = m->served == rec ? NULL : m->served;
	wlr_surface_synced_finish(&rec->synced);
	wlr_addon_finish(&rec->addon);
	free(rec);
}

static void surface_addon_destroy(struct wlr_addon *addon) {
	struct semantic_surface *rec = wl_container_of(addon, rec, addon);
	struct vitrin_shim *s = rec->shim;
	record_destroy(rec);
	/* The surface going away may have been the front toplevel's. Its unmap
	 * has normally said so already; this covers a surface destroyed while
	 * it still held the tree. */
	vitrin_semantic_front_changed(s);
}

static const struct wlr_addon_interface surface_addon_impl = {
	.name = "vitrin_semantic_surface_v1",
	.destroy = surface_addon_destroy,
};

/* ==== relay ========================================================== */

static struct semantic_surface *front_record(const struct vitrin_shim *s) {
	return record_for(vitrin_xdg_front_surface((struct vitrin_shim *)s));
}

static bool record_owns(const struct semantic_surface *rec) {
	return rec != NULL && (rec->resource != NULL || rec->current.native ||
				      rec->pending.changed);
}

bool vitrin_semantic_owns_tree(const struct vitrin_shim *s) {
	if (s->semantic.global == NULL) {
		return false;
	}
	return record_owns(front_record(s));
}

static bool upstream_live(const struct vitrin_shim *s) {
	return s->up.active;
}

/* Stage `len` bytes upstream, the tree of `rec`, unless they are the bytes this
 * file staged last and nothing has been staged since. */
static void relay(struct vitrin_shim *s, struct semantic_surface *rec, const uint8_t *bytes,
		uint32_t len, uint32_t nodes) {
	struct vitrin_semantic *m = &s->semantic;
	uint64_t digest = vitrin_semantic_digest(bytes, len);
	if (m->have_last && m->last_stage == s->up.trees_staged && m->last_len == len &&
			memcmp(m->last, bytes, len) == 0) {
		m->staged = rec;
		if (s->up.tree_fd < 0) {
			m->served = rec; /* the core has these bytes already */
		}
		vitrin_ledger_semantic_tree(s, VITRIN_LEDGER_SEMANTIC_UNCHANGED, len, nodes, digest,
			upstream_live(s), NULL);
		return;
	}
	uint8_t *copy = malloc(len);
	int fd = copy != NULL ? vitrin_upstream_tree_memfd(bytes, len) : -1;
	if (fd < 0) {
		free(copy);
		wlr_log(WLR_ERROR, "semantic: cannot put the app's tree in a sealed memfd: %s",
			strerror(errno));
		vitrin_ledger_semantic_tree(s, VITRIN_LEDGER_SEMANTIC_FAILED, len, nodes, digest,
			upstream_live(s), "memfd");
		return;
	}
	memcpy(copy, bytes, len);
	vitrin_upstream_stage_tree(s, fd, len, VITRIN_TREE_SOURCE_NATIVE);
	m->staged = rec;
	free(m->last);
	m->last = copy;
	m->last_len = len;
	m->last_stage = s->up.trees_staged;
	m->have_last = true;
	vitrin_ledger_semantic_tree(s, VITRIN_LEDGER_SEMANTIC_RELAYED, len, nodes, digest,
		upstream_live(s), NULL);
}

/* Bring the upstream tree in line with the front toplevel. The one place
 * both a commit and a change of front end up:
 *
 *   the front surface describes itself    its current tree, or the empty
 *                                         tree while it has set none
 *   it stopped, or another surface came   the empty tree, once; the bridge's
 *   to the front                          next tree goes up after it as for
 *                                         any app that never bound this
 *   neither                               nothing: the bridge's, as before
 *
 * The empty tree in the first two rows is what keeps the core from holding a
 * native tree that no longer describes the pixels on screen: page 15's
 * destroy, and its rule that the front toplevel's tree is the only one. */
static void settle(struct vitrin_shim *s) {
	struct vitrin_semantic *m = &s->semantic;
	if (!s->xdg_wired) {
		/* Teardown: the upstream link is already closed, and the surfaces
		 * going away in wl_display_destroy_clients describe nothing any
		 * more. Relaying for them would only put trees nobody receives in
		 * the ledger. */
		return;
	}
	struct semantic_surface *rec = front_record(s);
	if (record_owns(rec)) {
		m->owned = true;
		if (rec->current.native && rec->current.bytes != NULL) {
			relay(s, rec, rec->current.bytes, rec->current.len, rec->current.nodes);
		} else {
			relay(s, NULL, empty_tree, sizeof(empty_tree), 0);
		}
	} else if (m->owned) {
		m->owned = false;
		relay(s, NULL, empty_tree, sizeof(empty_tree), 0);
	}
}

static void synced_commit(struct wlr_surface_synced *synced) {
	struct semantic_surface *rec = wl_container_of(synced, rec, synced);
	struct vitrin_shim *s = rec->shim;
	if (!rec->current.changed) {
		return;
	}
	rec->current.changed = false;
	if (front_record(s) != rec) {
		/* Kept as the surface's current tree; relayed if the surface
		 * comes to the front (vitrin_semantic_front_changed). A toplevel's
		 * first tree lands here: wlroots runs this hook before the role
		 * commit that maps the toplevel. */
		if (rec->current.native) {
			vitrin_ledger_semantic_tree(s, VITRIN_LEDGER_SEMANTIC_HELD, rec->current.len,
				rec->current.nodes, rec->current.digest, upstream_live(s), NULL);
		}
		return;
	}
	settle(s);
}

void vitrin_semantic_tree_sent(struct vitrin_shim *s, bool native) {
	s->semantic.served = native ? s->semantic.staged : NULL;
}

/* ==== ask ============================================================ */

/* Tell the core that it gets no rows for `serial`. */
static void decline(struct vitrin_shim *s, uint32_t serial, const char *why) {
	if (!upstream_live(s)) {
		return; /* teardown: nobody waits any more */
	}
	vitrin_upstream_decline_rows(s, serial);
	vitrin_ledger_rows_declined(s, serial, why);
}

/* Answer the core for every ask of `rec` it still waits for. The asks stay
 * open: the app owes each its set_rows, which is then nobody's and dropped. */
static void decline_owed(struct semantic_surface *rec, const char *why) {
	for (int i = 0; rec->asks != NULL && i < MAX_OPEN_ASKS; i++) {
		if (rec->asks[i].open && rec->asks[i].owed) {
			rec->asks[i].owed = false;
			decline(rec->shim, rec->asks[i].serial, why);
		}
	}
	if (rec->shim->semantic.asked == rec) {
		rec->shim->semantic.asked = NULL;
	}
}

/* The object, or its surface, is gone, and its asks with it. */
static void drop_asks(struct semantic_surface *rec, const char *why) {
	decline_owed(rec, why);
	free(rec->asks);
	rec->asks = NULL;
}

/* The open ask of `rec` that `serial` names, or NULL. */
static struct rows_ask *find_ask(const struct semantic_surface *rec, uint32_t serial) {
	for (int i = 0; rec->asks != NULL && i < MAX_OPEN_ASKS; i++) {
		if (rec->asks[i].open && rec->asks[i].serial == serial) {
			return &rec->asks[i];
		}
	}
	return NULL;
}

/* A place for one more ask, or NULL: the app has left MAX_OPEN_ASKS open, or
 * there is no memory for the first. */
static struct rows_ask *new_ask(struct semantic_surface *rec) {
	if (rec->asks == NULL) {
		rec->asks = calloc(MAX_OPEN_ASKS, sizeof(*rec->asks));
	}
	for (int i = 0; rec->asks != NULL && i < MAX_OPEN_ASKS; i++) {
		if (!rec->asks[i].open) {
			return &rec->asks[i];
		}
	}
	return NULL;
}

void vitrin_semantic_request_rows(struct vitrin_shim *s, uint32_t serial,
		const struct vitrin_rows_range *range) {
	struct semantic_surface *rec = front_record(s);
	if (rec == NULL || rec->resource == NULL || !rec->current.native) {
		decline(s, serial, "no_native_tree");
		return;
	}
	if (s->semantic.served != rec) {
		/* The core still has the tree of the window that was in front, and
		 * two windows may give their lists one name. */
		decline(s, serial, "not_in_front");
		return;
	}
	if (wl_resource_get_version(rec->resource) <
			VITRIN_SEMANTIC_SURFACE_V1_ROWS_REQUESTED_SINCE_VERSION) {
		decline(s, serial, "not_offered");
		return;
	}
	struct rows_ask *ask = new_ask(rec);
	if (ask == NULL) {
		decline(s, serial, "too_many_open");
		return;
	}
	*ask = (struct rows_ask){.open = true, .owed = true, .serial = serial, .range = *range};
	s->semantic.asked = rec;
	struct wl_array container = {.size = range->key_len, .data = ask->range.key};
	vitrin_semantic_surface_v1_send_rows_requested(rec->resource, serial, &container,
		range->first, range->count);
}

void vitrin_semantic_front_changed(struct vitrin_shim *s) {
	if (s->semantic.global == NULL) {
		return;
	}
	/* The core asked about the window that was in front, and only one that
	 * was has asks it waits for. */
	struct semantic_surface *asked = s->semantic.asked;
	if (asked != NULL && asked != front_record(s)) {
		decline_owed(asked, "not_in_front");
	}
	settle(s);
}

/* ==== the protocol =================================================== */

static struct semantic_surface *surface_from_resource(struct wl_resource *resource) {
	return wl_resource_get_user_data(resource);
}

/* The two requests that carry a payload. */
enum payload_of { SET_TREE, SET_ROWS };

static void post_refusal(struct wl_resource *resource, enum payload_of request, uint32_t code,
		const char *error, const char *rule, uint32_t size) {
	struct semantic_surface *rec = surface_from_resource(resource);
	if (request == SET_TREE) {
		vitrin_ledger_semantic_refused(rec->shim, error, rule, size);
	} else {
		vitrin_ledger_rows_refused(rec->shim, error, rule, size);
	}
	wl_resource_post_error(resource, code, "%s: %s", error, rule);
}

/* Read `size` bytes of a sealed memfd. False, with `*why` set, when the fd is
 * not one (set_tree's invalid_fd). */
static bool read_sealed(int fd, uint32_t size, uint8_t *out, const char **why) {
	int seals = fcntl(fd, F_GET_SEALS);
	int need = F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
	if (seals < 0) {
		*why = "not_a_memfd";
		return false;
	}
	if ((seals & need) != need) {
		*why = "not_sealed";
		return false;
	}
	struct stat sb;
	if (fstat(fd, &sb) != 0 || sb.st_size < 0 || (uint64_t)sb.st_size < size) {
		*why = "shorter_than_size";
		return false;
	}
	size_t got = 0;
	while (got < size) {
		ssize_t n = pread(fd, out + got, size - got, (off_t)got);
		if (n < 0 && errno == EINTR) {
			continue;
		}
		if (n <= 0) {
			*why = "unreadable";
			return false;
		}
		got += (size_t)n;
	}
	return true;
}

/* A payload's bytes, or NULL with the app's error posted. The checks that come
 * before the payload's own, the same for both requests and in the order page
 * 15 states: the format, the size, the fd, which this closes. */
static uint8_t *take_payload(struct wl_resource *resource, enum payload_of request, int fd,
		uint32_t size, uint32_t format) {
	if (format != VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1) {
		close(fd);
		post_refusal(resource, request, VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_FORMAT,
			"invalid_format", "not_a_format_entry", size);
		return NULL;
	}
	if (size > VITRIN_TREE_MAX_BYTES) {
		close(fd);
		post_refusal(resource, request, VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_TREE,
			"invalid_tree", vitrin_semantic_check_name(VITRIN_SEMANTIC_TOO_LARGE), size);
		return NULL;
	}
	uint8_t *bytes = malloc(size > 0 ? size : 1);
	if (bytes == NULL) {
		close(fd);
		wl_resource_post_no_memory(resource);
		return NULL;
	}
	const char *why = NULL;
	bool read = read_sealed(fd, size, bytes, &why);
	close(fd);
	if (!read) {
		free(bytes);
		post_refusal(resource, request, VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_FD,
			"invalid_fd", why, size);
		return NULL;
	}
	return bytes;
}

/* True if the payload passed `c`; otherwise the app's error is posted. */
static bool payload_passed(struct wl_resource *resource, enum payload_of request,
		enum vitrin_semantic_check c, uint32_t size) {
	if (c == VITRIN_SEMANTIC_NO_MEMORY) {
		wl_resource_post_no_memory(resource);
	} else if (c != VITRIN_SEMANTIC_OK) {
		post_refusal(resource, request, VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_TREE,
			"invalid_tree", vitrin_semantic_check_name(c), size);
	}
	return c == VITRIN_SEMANTIC_OK;
}

static void surface_handle_set_tree(struct wl_client *client, struct wl_resource *resource,
		int32_t fd, uint32_t size, uint32_t format) {
	(void)client;
	struct semantic_surface *rec = surface_from_resource(resource);
	uint8_t *bytes = take_payload(resource, SET_TREE, fd, size, format);
	if (bytes == NULL) {
		return;
	}
	uint32_t nodes = 0;
	enum vitrin_semantic_check c = vitrin_semantic_check_payload(bytes, size,
		(uint32_t)wl_resource_get_version(resource), &nodes);
	if (!payload_passed(resource, SET_TREE, c, size)) {
		free(bytes);
		return;
	}
	free(rec->pending.bytes);
	rec->pending = (struct tree_state){
		.changed = true,
		.native = true,
		.bytes = bytes,
		.len = size,
		.nodes = nodes,
		.digest = vitrin_semantic_digest(bytes, size),
	};
}

/* The app's answer to one rows_requested. Not surface state: it goes up at
 * once, or not at all. */
static void surface_handle_set_rows(struct wl_client *client, struct wl_resource *resource,
		uint32_t serial, int32_t fd, uint32_t size, uint32_t format) {
	(void)client;
	struct semantic_surface *rec = surface_from_resource(resource);
	struct rows_ask *ask = find_ask(rec, serial);
	if (ask == NULL) {
		close(fd);
		post_refusal(resource, SET_ROWS, VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_SERIAL,
			"invalid_serial", "not_an_open_ask", size);
		return;
	}
	uint8_t *bytes = take_payload(resource, SET_ROWS, fd, size, format);
	if (bytes == NULL) {
		return;
	}
	uint32_t nodes = 0;
	enum vitrin_semantic_check c = vitrin_semantic_check_rows(bytes, size,
		(uint32_t)wl_resource_get_version(resource), &ask->range, &nodes);
	if (!payload_passed(resource, SET_ROWS, c, size)) {
		free(bytes);
		return;
	}
	ask->open = false;
	if (!ask->owed) {
		/* Declined for the app while it was still at it: nobody waits. */
	} else if (nodes == 0) {
		decline(rec->shim, serial, "app_has_none");
	} else if (!vitrin_upstream_push_rows(rec->shim, serial, bytes, size)) {
		decline(rec->shim, serial, "memfd");
	} else {
		vitrin_ledger_rows_relayed(rec->shim, serial, size, nodes,
			vitrin_semantic_digest(bytes, size));
	}
	free(bytes);
}

static void surface_handle_destroy(struct wl_client *client, struct wl_resource *resource) {
	(void)client;
	wl_resource_destroy(resource);
}

static const struct vitrin_semantic_surface_v1_interface surface_impl = {
	.destroy = surface_handle_destroy,
	.set_tree = surface_handle_set_tree,
	.set_rows = surface_handle_set_rows,
};

/* The object is gone (its destroy request, or its client). The record stays
 * with the surface: a tree set and not committed is discarded, and the next
 * commit clears the surface's tree. */
static void surface_resource_destroy(struct wl_resource *resource) {
	struct semantic_surface *rec = surface_from_resource(resource);
	rec->resource = NULL;
	drop_asks(rec, "object_destroyed");
	free(rec->pending.bytes);
	rec->pending = (struct tree_state){.changed = true, .native = false};
}

/* An object that outlived its wl_surface has no record: its user data is the
 * shim, and every request but destroy is no_surface. */
static void orphan_handle_set_tree(struct wl_client *client, struct wl_resource *resource,
		int32_t fd, uint32_t size, uint32_t format) {
	(void)client;
	(void)format;
	close(fd);
	vitrin_ledger_semantic_refused(wl_resource_get_user_data(resource), "no_surface",
		"surface_destroyed", size);
	wl_resource_post_error(resource, VITRIN_SEMANTIC_SURFACE_V1_ERROR_NO_SURFACE,
		"no_surface: the wl_surface was destroyed");
}

static void orphan_handle_set_rows(struct wl_client *client, struct wl_resource *resource,
		uint32_t serial, int32_t fd, uint32_t size, uint32_t format) {
	(void)client;
	(void)serial;
	(void)format;
	close(fd);
	vitrin_ledger_rows_refused(wl_resource_get_user_data(resource), "no_surface",
		"surface_destroyed", size);
	wl_resource_post_error(resource, VITRIN_SEMANTIC_SURFACE_V1_ERROR_NO_SURFACE,
		"no_surface: the wl_surface was destroyed");
}

static const struct vitrin_semantic_surface_v1_interface orphan_impl = {
	.destroy = surface_handle_destroy,
	.set_tree = orphan_handle_set_tree,
	.set_rows = orphan_handle_set_rows,
};

static void orphan(struct wl_resource *resource, struct vitrin_shim *s) {
	wl_resource_set_implementation(resource, &orphan_impl, s, NULL);
}

static void manager_handle_destroy(struct wl_client *client, struct wl_resource *resource) {
	(void)client;
	wl_resource_destroy(resource);
}

static void manager_handle_get_semantic_surface(struct wl_client *client,
		struct wl_resource *manager, uint32_t id, struct wl_resource *surface_resource) {
	struct vitrin_shim *s = wl_resource_get_user_data(manager);
	struct wlr_surface *surface = wlr_surface_from_resource(surface_resource);
	struct semantic_surface *rec = record_for(surface);
	if (rec != NULL && rec->resource != NULL) {
		wl_resource_post_error(manager, VITRIN_SEMANTIC_MANAGER_V1_ERROR_SURFACE_EXISTS,
			"the wl_surface already has a vitrin_semantic_surface_v1");
		return;
	}
	struct wl_resource *resource = wl_resource_create(client,
		&vitrin_semantic_surface_v1_interface, wl_resource_get_version(manager), id);
	if (resource == NULL) {
		wl_client_post_no_memory(client);
		return;
	}
	if (rec == NULL) {
		rec = calloc(1, sizeof(*rec));
		if (rec == NULL) {
			wl_resource_destroy(resource);
			wl_client_post_no_memory(client);
			return;
		}
		if (!wlr_surface_synced_init(&rec->synced, surface, &synced_impl, &rec->pending,
				&rec->current)) {
			free(rec);
			wl_resource_destroy(resource);
			wl_client_post_no_memory(client);
			return;
		}
		rec->shim = s;
		rec->surface = surface;
		wlr_addon_init(&rec->addon, &surface->addons, NULL, &surface_addon_impl);
	}
	/* A destroy not yet committed stays pending: page 15 says the surface
	 * has no tree at that commit, and a new object does not take it back.
	 * The commit then finds an object with no tree, which relays the empty
	 * tree until the new object sets one. */
	rec->resource = resource;
	wl_resource_set_implementation(resource, &surface_impl, rec, surface_resource_destroy);
	vitrin_ledger_semantic_surface(s);
}

static const struct vitrin_semantic_manager_v1_interface manager_impl = {
	.destroy = manager_handle_destroy,
	.get_semantic_surface = manager_handle_get_semantic_surface,
};

static void manager_bind(struct wl_client *client, void *data, uint32_t version, uint32_t id) {
	struct wl_resource *resource =
		wl_resource_create(client, &vitrin_semantic_manager_v1_interface, version, id);
	if (resource == NULL) {
		wl_client_post_no_memory(client);
		return;
	}
	wl_resource_set_implementation(resource, &manager_impl, data, NULL);
}

void vitrin_semantic_create(struct vitrin_shim *s) {
	struct vitrin_semantic *m = &s->semantic;
	m->shim = s;
	m->global = wl_global_create(s->display, &vitrin_semantic_manager_v1_interface,
		SEMANTIC_VERSION, s, manager_bind);
	if (m->global == NULL) {
		wlr_log(WLR_ERROR,
			"vitrin_semantic_manager_v1 could not be created; an app that pushes its own "
			"tree will find no such global, and only the accessibility bridge describes it");
	}
}

void vitrin_semantic_finish(struct vitrin_shim *s) {
	struct vitrin_semantic *m = &s->semantic;
	/* The global is display-owned and went with wl_display_destroy; every
	 * record went with its surface, inside wl_display_destroy_clients. */
	m->global = NULL;
	free(m->last);
	m->last = NULL;
	m->have_last = false;
}
