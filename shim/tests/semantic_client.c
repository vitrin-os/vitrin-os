/* semantic_client.c -- a Wayland client that speaks vitrin-semantic-v1, for
 * the P2.5.2 component test (tests/acceptance/native_tree.sh).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * An app that describes itself through `vitrin_semantic_surface_v1` is what
 * the shim's relay exists for, and no toolkit speaks the protocol yet (P2.5.4
 * is the demo app). So this client does, in two modes, and prints every
 * digest it computed so the script can match the trees it set to the
 * `EV push_tree ... digest=` lines tests/mock_core.c traces:
 *
 *   --sequence   one toplevel, a fixed run of commits, each printed as
 *                `STEP n name=... digest=HEX push=yes|no`, where `push`
 *                is what page 15 says the shim must relay for it:
 *
 *                  t0        tree T0 + buffer, the commit that maps   yes
 *                  t0-again  tree T0 again + buffer                   no
 *                  t1        tree T1 + buffer                         yes
 *                  t2        tree T2, no buffer                       yes
 *                  pixels    buffer only, no set_tree                 no
 *                  deep      a 65536-node chain, no buffer            yes
 *                  destroy   destroy the object, then commit          yes (the empty tree)
 *
 *   --bad        one fresh connection per malformed request, each mapping a
 *                toplevel first so its surface is the front one, then
 *                getting the object and making the bad request; prints
 *                `BAD name=... want=IFACE:CODE got=IFACE:CODE result=ok|wrong`.
 *                Then one more connection sets a good tree and destroys it
 *                (`GOOD digest=...`, `EMPTY digest=...`), which is what says
 *                the shim survived every one of them.
 *
 *   --rows       version 2 (P2.5.7): one toplevel with a list that draws 5 of
 *                its 10000 rows, asked by the mock core for (in this order)
 *                rows 5 to 7, rows of a node it does not have, the list's
 *                last two, and rows it never gives while its window is in
 *                front. It answers the first three last to first, maps a
 *                second toplevel over the first, and only then answers the
 *                fourth. Then, on a second connection asked the same, it
 *                destroys the object and answers none. Prints `ASKED serial=N key=K first=N count=N` for
 *                each, `ROWS serial=N digest=HEX` or `NONE serial=N` for each
 *                answer, and `LATE serial=N`.
 *
 *   --rows-bad   version 2: one fresh connection per refused set_rows, or
 *                set_tree with one of version 2's properties, asked for rows
 *                5 to 7 of its list first. `BAD` lines as --bad's, then one
 *                good answer on one more connection (`ROWS ...`).
 *
 * --sequence binds version 1, whose apps are never asked, and --bad version 2.
 *
 * Each step waits for its frame callback, so one step is one upstream commit
 * at most and the script can count push_trees per step.
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#include <wayland-client.h>

#include "vitrin-semantic-v1-client-protocol.h"
#include "xdg-shell-client-protocol.h"

#define FRAME_TIMEOUT_MS 3000
#define SETTLE_MS 60

static FILE *g_out;

static void say(const char *fmt, ...) {
	va_list ap;
	va_start(ap, fmt);
	vfprintf(g_out, fmt, ap);
	va_end(ap);
	fputc('\n', g_out);
	fflush(g_out);
}

static uint64_t fnv1a(const uint8_t *p, size_t len) {
	uint64_t h = 0xcbf29ce484222325ull;
	for (size_t i = 0; i < len; i++) {
		h ^= p[i];
		h *= 0x100000001b3ull;
	}
	return h;
}

/* ==== building canonical_v1 ========================================== */

struct tb {
	uint8_t *p;
	size_t len, cap;
};

static void tb_put(struct tb *t, const void *data, size_t n) {
	if (t->len + n > t->cap) {
		size_t cap = t->cap ? t->cap * 2 : 256;
		while (cap < t->len + n) {
			cap *= 2;
		}
		t->p = realloc(t->p, cap);
		if (t->p == NULL) {
			abort();
		}
		t->cap = cap;
	}
	memcpy(t->p + t->len, data, n);
	t->len += n;
}

static void tb_u32(struct tb *t, uint32_t v) {
	uint8_t b[4] = {v & 0xff, v >> 8 & 0xff, v >> 16 & 0xff, v >> 24 & 0xff};
	tb_put(t, b, 4);
}

static void tb_patch(struct tb *t, size_t at, uint32_t v) {
	t->p[at] = v & 0xff;
	t->p[at + 1] = v >> 8 & 0xff;
	t->p[at + 2] = v >> 16 & 0xff;
	t->p[at + 3] = v >> 24 & 0xff;
}

struct prop {
	uint32_t id;
	const char *bytes;
	uint32_t len; /* 0 with bytes set: strlen(bytes) */
};

struct node {
	uint32_t id, role;
	uint32_t flags; /* 1 = bounds */
	int32_t x, y, w, h;
	uint32_t n_states;
	const uint32_t *states;
	uint32_t n_kids;
	const uint32_t *kids;
	uint32_t n_props;
	const struct prop *props;
	int32_t len_skew; /* added to the record_len, to break it on purpose */
};

#define ROLE_WINDOW 133
#define ROLE_BUTTON 18
#define ROLE_LABEL 3
#define ROLE_LIST_ITEM 7
#define ROLE_LIST 24
#define PROP_NAME 1
#define PROP_VALUE 3
#define PROP_POSITION_IN_SET 4
#define PROP_SIZE_OF_SET 5
#define PROP_CONFIDENCE 0x8000u
#define PROP_SOURCE_KEY 0x8001u
#define PROP_CHILDREN_OMITTED 0x8002u
#define STATE_FOCUSED 0
#define STATE_CHECKABLE 9
#define STATE_SYNTHETIC 0x8001u

static void tb_header(struct tb *t, uint32_t format, uint32_t n, uint32_t root) {
	tb_put(t, "VTRE", 4);
	tb_u32(t, format);
	tb_u32(t, n);
	tb_u32(t, root);
}

static void tb_node(struct tb *t, const struct node *n) {
	size_t at = t->len;
	tb_u32(t, 0);
	tb_u32(t, n->id);
	tb_u32(t, n->role);
	tb_u32(t, n->flags);
	tb_u32(t, (uint32_t)n->x);
	tb_u32(t, (uint32_t)n->y);
	tb_u32(t, (uint32_t)n->w);
	tb_u32(t, (uint32_t)n->h);
	tb_u32(t, n->n_states);
	for (uint32_t i = 0; i < n->n_states; i++) {
		tb_u32(t, n->states[i]);
	}
	tb_u32(t, n->n_kids);
	for (uint32_t i = 0; i < n->n_kids; i++) {
		tb_u32(t, n->kids[i]);
	}
	tb_u32(t, n->n_props);
	for (uint32_t i = 0; i < n->n_props; i++) {
		uint32_t len = n->props[i].len ? n->props[i].len : (uint32_t)strlen(n->props[i].bytes);
		tb_u32(t, n->props[i].id);
		tb_u32(t, len);
		tb_put(t, n->props[i].bytes, len);
	}
	tb_patch(t, at, (uint32_t)((int64_t)(t->len - at - 4) + n->len_skew));
}

/* A small window: root 1 with a button (2) and a label (3). `label` names
 * the button, so T0, T1 and T2 differ in one string. */
static void tree_window(struct tb *t, const char *label, bool checked) {
	static const uint32_t kids[] = {2, 3};
	static const uint32_t focused[] = {STATE_FOCUSED};
	static const uint32_t checkable[] = {STATE_CHECKABLE};
	const struct prop root_props[] = {{PROP_NAME, "semantic-client", 0}};
	const struct prop button_props[] = {{PROP_NAME, label, 0}, {PROP_SOURCE_KEY, "btn", 0}};
	const struct prop label_props[] = {{PROP_VALUE, "hello", 0}, {PROP_SOURCE_KEY, "lbl", 0}};
	tb_header(t, 1, 3, 1);
	tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .flags = 1, .w = 400, .h = 300,
			   .n_kids = 2, .kids = kids, .n_props = 1, .props = root_props});
	tb_node(t, &(struct node){.id = 2, .role = ROLE_BUTTON, .flags = 1, .x = 10, .y = 10,
			   .w = 80, .h = 24, .n_states = 1,
			   .states = checked ? checkable : focused, .n_props = 2,
			   .props = button_props});
	tb_node(t, &(struct node){.id = 3, .role = ROLE_LABEL, .n_props = 2, .props = label_props});
}

/* `n` nodes, each the only child of the one before: the depth a recursive
 * reader would overflow on, at the node bound. */
static void tree_chain(struct tb *t, uint32_t n) {
	tb_header(t, 1, n, 1);
	for (uint32_t id = 1; id <= n; id++) {
		uint32_t kid = id + 1;
		tb_node(t, &(struct node){.id = id, .role = ROLE_LABEL, .n_kids = id < n ? 1 : 0,
				   .kids = &kid});
	}
}

/* ==== memfds ========================================================= */

static int memfd_with(const uint8_t *p, size_t len, bool seal) {
	int fd = memfd_create("semantic-client", MFD_CLOEXEC | MFD_ALLOW_SEALING);
	if (fd < 0) {
		perror("memfd_create");
		exit(2);
	}
	size_t off = 0;
	while (off < len) {
		ssize_t w = write(fd, p + off, len - off);
		if (w <= 0) {
			perror("write");
			exit(2);
		}
		off += (size_t)w;
	}
	if (seal && fcntl(fd, F_ADD_SEALS, F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE | F_SEAL_SEAL) != 0) {
		perror("F_ADD_SEALS");
		exit(2);
	}
	return fd;
}

/* ==== the Wayland side =============================================== */

/* One rows_requested, as it arrived. */
struct asked {
	uint32_t serial, first, count;
	char key[256];
};

struct app {
	struct wl_display *display;
	uint32_t version; /* of vitrin_semantic_manager_v1, to bind */
	struct asked asked[8];
	int n_asked;
	struct wl_compositor *compositor;
	struct wl_shm *shm;
	struct xdg_wm_base *wm_base;
	struct vitrin_semantic_manager_v1 *manager;
	struct wl_surface *surface;
	struct xdg_surface *xdg_surface;
	struct xdg_toplevel *toplevel;
	struct vitrin_semantic_surface_v1 *semantic;
	int32_t width, height;
	bool configured;
	bool frame_done;
	uint32_t color;
};

static void registry_global(void *data, struct wl_registry *reg, uint32_t name,
		const char *iface, uint32_t version) {
	struct app *a = data;
	if (strcmp(iface, wl_compositor_interface.name) == 0) {
		a->compositor = wl_registry_bind(reg, name, &wl_compositor_interface,
			version < 4 ? version : 4);
	} else if (strcmp(iface, wl_shm_interface.name) == 0) {
		a->shm = wl_registry_bind(reg, name, &wl_shm_interface, 1);
	} else if (strcmp(iface, xdg_wm_base_interface.name) == 0) {
		a->wm_base = wl_registry_bind(reg, name, &xdg_wm_base_interface, 1);
	} else if (strcmp(iface, vitrin_semantic_manager_v1_interface.name) == 0) {
		a->manager = wl_registry_bind(reg, name, &vitrin_semantic_manager_v1_interface,
			version < a->version ? version : a->version);
	}
}

static void registry_remove(void *data, struct wl_registry *reg, uint32_t name) {
	(void)data;
	(void)reg;
	(void)name;
}

static const struct wl_registry_listener registry_listener = {
	.global = registry_global,
	.global_remove = registry_remove,
};

static void wm_ping(void *data, struct xdg_wm_base *wm, uint32_t serial) {
	(void)data;
	xdg_wm_base_pong(wm, serial);
}

static const struct xdg_wm_base_listener wm_listener = {.ping = wm_ping};

static void xdg_surface_configure(void *data, struct xdg_surface *xs, uint32_t serial) {
	struct app *a = data;
	xdg_surface_ack_configure(xs, serial);
	a->configured = true;
}

static const struct xdg_surface_listener xdg_surface_listener = {.configure = xdg_surface_configure};

static void toplevel_configure(void *data, struct xdg_toplevel *t, int32_t w, int32_t h,
		struct wl_array *states) {
	(void)t;
	(void)states;
	struct app *a = data;
	if (w > 0 && h > 0) {
		a->width = w;
		a->height = h;
	}
}

static void toplevel_close(void *data, struct xdg_toplevel *t) {
	(void)data;
	(void)t;
}

static const struct xdg_toplevel_listener toplevel_listener = {
	.configure = toplevel_configure,
	.close = toplevel_close,
};

static void frame_cb(void *data, struct wl_callback *cb, uint32_t time) {
	(void)time;
	struct app *a = data;
	a->frame_done = true;
	wl_callback_destroy(cb);
}

static const struct wl_callback_listener frame_listener = {.done = frame_cb};

static void buffer_release(void *data, struct wl_buffer *b) {
	(void)data;
	wl_buffer_destroy(b);
}

static const struct wl_buffer_listener buffer_listener = {.release = buffer_release};

static int64_t now_ms(void) {
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

/* Dispatch until `*flag` or `ms` pass. False on a connection error. */
static bool dispatch_until(struct app *a, const bool *flag, int ms) {
	int64_t end = now_ms() + ms;
	while (flag == NULL || !*flag) {
		int64_t left = end - now_ms();
		if (left <= 0) {
			return true;
		}
		while (wl_display_prepare_read(a->display) != 0) {
			if (wl_display_dispatch_pending(a->display) < 0) {
				return false;
			}
		}
		if (wl_display_flush(a->display) < 0 && errno != EAGAIN) {
			wl_display_cancel_read(a->display);
			return false;
		}
		struct pollfd pfd = {.fd = wl_display_get_fd(a->display), .events = POLLIN};
		int r = poll(&pfd, 1, (int)left);
		if (r > 0) {
			if (wl_display_read_events(a->display) < 0) {
				return false;
			}
		} else {
			wl_display_cancel_read(a->display);
		}
		if (wl_display_dispatch_pending(a->display) < 0) {
			return false;
		}
	}
	return true;
}

/* A fresh solid buffer the size of the window, destroyed on release. */
static struct wl_buffer *new_buffer(struct app *a) {
	int32_t stride = a->width * 4;
	size_t size = (size_t)stride * (size_t)a->height;
	int fd = memfd_create("semantic-client-shm", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, (off_t)size) != 0) {
		perror("shm");
		exit(2);
	}
	uint32_t *px = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (px == MAP_FAILED) {
		perror("mmap");
		exit(2);
	}
	for (size_t i = 0; i < size / 4; i++) {
		px[i] = a->color;
	}
	munmap(px, size);
	a->color += 0x00103020u;
	struct wl_shm_pool *pool = wl_shm_create_pool(a->shm, fd, (int32_t)size);
	struct wl_buffer *b = wl_shm_pool_create_buffer(pool, 0, a->width, a->height, stride,
		WL_SHM_FORMAT_XRGB8888);
	wl_shm_pool_destroy(pool);
	close(fd);
	wl_buffer_add_listener(b, &buffer_listener, NULL);
	return b;
}

static void rows_requested(void *data, struct vitrin_semantic_surface_v1 *semantic,
		uint32_t serial, struct wl_array *container, uint32_t first, uint32_t count) {
	(void)semantic;
	struct app *a = data;
	if (a->n_asked == (int)(sizeof(a->asked) / sizeof(a->asked[0])) || container->size > 255) {
		fprintf(stderr, "semantic-client: an ask this test does not expect\n");
		exit(2);
	}
	struct asked *k = &a->asked[a->n_asked++];
	*k = (struct asked){.serial = serial, .first = first, .count = count};
	memcpy(k->key, container->data, container->size);
}

static const struct vitrin_semantic_surface_v1_listener semantic_listener = {
	.rows_requested = rows_requested,
};

static void get_semantic(struct app *a) {
	a->semantic = vitrin_semantic_manager_v1_get_semantic_surface(a->manager, a->surface);
	vitrin_semantic_surface_v1_add_listener(a->semantic, &semantic_listener, a);
}

static void make_window(struct app *a) {
	a->surface = wl_compositor_create_surface(a->compositor);
	a->xdg_surface = xdg_wm_base_get_xdg_surface(a->wm_base, a->surface);
	xdg_surface_add_listener(a->xdg_surface, &xdg_surface_listener, a);
	a->toplevel = xdg_surface_get_toplevel(a->xdg_surface);
	xdg_toplevel_add_listener(a->toplevel, &toplevel_listener, a);
	xdg_toplevel_set_title(a->toplevel, "semantic-client");
}

static bool connect_app(struct app *a, uint32_t version) {
	memset(a, 0, sizeof(*a));
	a->version = version;
	a->color = 0xff204060u;
	a->width = 400;
	a->height = 300;
	a->display = wl_display_connect(NULL);
	if (a->display == NULL) {
		fprintf(stderr, "semantic-client: cannot connect\n");
		return false;
	}
	struct wl_registry *reg = wl_display_get_registry(a->display);
	wl_registry_add_listener(reg, &registry_listener, a);
	wl_display_roundtrip(a->display);
	if (a->compositor == NULL || a->shm == NULL || a->wm_base == NULL) {
		fprintf(stderr, "semantic-client: missing a core global\n");
		return false;
	}
	if (a->manager == NULL) {
		say("NO-GLOBAL vitrin_semantic_manager_v1");
		return false;
	}
	xdg_wm_base_add_listener(a->wm_base, &wm_listener, a);
	make_window(a);
	return true;
}

/* The initial commit and its configure: the surface may now map. */
static bool configure_app(struct app *a) {
	wl_surface_commit(a->surface);
	if (!dispatch_until(a, &a->configured, FRAME_TIMEOUT_MS) || !a->configured) {
		fprintf(stderr, "semantic-client: no configure\n");
		return false;
	}
	return true;
}

/* Commit with a frame callback and wait for it, then let the upstream
 * settle. False on a connection error (a protocol error included). */
static bool commit_and_wait(struct app *a) {
	a->frame_done = false;
	struct wl_callback *cb = wl_surface_frame(a->surface);
	wl_callback_add_listener(cb, &frame_listener, a);
	wl_surface_commit(a->surface);
	if (!dispatch_until(a, &a->frame_done, FRAME_TIMEOUT_MS)) {
		return false;
	}
	if (!a->frame_done) {
		say("WARN frame callback not seen within %d ms", FRAME_TIMEOUT_MS);
	}
	return dispatch_until(a, NULL, SETTLE_MS);
}

static void attach_new(struct app *a) {
	wl_surface_attach(a->surface, new_buffer(a), 0, 0);
	wl_surface_damage_buffer(a->surface, 0, 0, a->width, a->height);
}

static void set_tree(struct app *a, const struct tb *t) {
	int fd = memfd_with(t->p, t->len, true);
	vitrin_semantic_surface_v1_set_tree(a->semantic, fd, (uint32_t)t->len,
		VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1);
	close(fd);
}

static const uint8_t empty_tree[16] = {'V', 'T', 'R', 'E', 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};

/* ==== --sequence ===================================================== */

static int run_sequence(void) {
	struct app a;
	if (!connect_app(&a, 1)) {
		return 1;
	}
	get_semantic(&a);
	if (!configure_app(&a)) {
		return 1;
	}
	struct tb t0 = {0}, t1 = {0}, t2 = {0}, deep = {0};
	tree_window(&t0, "OK", false);
	tree_window(&t1, "Cancel", false);
	tree_window(&t2, "Cancel", true);
	tree_chain(&deep, 65536);

	int step = 0;
#define STEP(name, digest, push)                                                              \
	do {                                                                                  \
		if (!commit_and_wait(&a)) {                                                   \
			say("FAIL step %s: connection error %d", name,                         \
				wl_display_get_error(a.display));                                     \
			return 1;                                                             \
		}                                                                             \
		say("STEP %d name=%s digest=%016llx push=%s", step++, name,                  \
			(unsigned long long)(digest), push);                                          \
	} while (0)

	set_tree(&a, &t0);
	attach_new(&a);
	STEP("t0", fnv1a(t0.p, t0.len), "yes");

	set_tree(&a, &t0);
	attach_new(&a);
	STEP("t0-again", fnv1a(t0.p, t0.len), "no");

	set_tree(&a, &t1);
	attach_new(&a);
	STEP("t1", fnv1a(t1.p, t1.len), "yes");

	set_tree(&a, &t2);
	STEP("t2", fnv1a(t2.p, t2.len), "yes");

	attach_new(&a);
	STEP("pixels", fnv1a(t2.p, t2.len), "no");

	set_tree(&a, &deep);
	STEP("deep", fnv1a(deep.p, deep.len), "yes");

	vitrin_semantic_surface_v1_destroy(a.semantic);
	a.semantic = NULL;
	STEP("destroy", fnv1a(empty_tree, sizeof(empty_tree)), "yes");
#undef STEP

	say("SUMMARY status=done steps=%d deep_size=%zu", step, deep.len);
	free(t0.p);
	free(t1.p);
	free(t2.p);
	free(deep.p);
	wl_display_disconnect(a.display);
	return 0;
}

/* ==== --bad ========================================================== */

enum bad_kind { BAD_TREE, BAD_FORMAT, BAD_UNSEALED, BAD_SHORT, BAD_NOT_MEMFD, BAD_TOO_LARGE,
	BAD_NO_SURFACE, BAD_EXISTS };

struct bad_case {
	const char *name;
	enum bad_kind kind;
	const char *want_iface;
	uint32_t want_code;
};

#define SURF "vitrin_semantic_surface_v1"
#define E_SURFACE VITRIN_SEMANTIC_SURFACE_V1_ERROR_NO_SURFACE
#define E_FORMAT VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_FORMAT
#define E_FD VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_FD
#define E_TREE VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_TREE

static const struct bad_case bad_cases[] = {
	{"format", BAD_FORMAT, SURF, E_FORMAT},
	{"not_memfd", BAD_NOT_MEMFD, SURF, E_FD},
	{"unsealed", BAD_UNSEALED, SURF, E_FD},
	{"short_file", BAD_SHORT, SURF, E_FD},
	{"too_large", BAD_TOO_LARGE, SURF, E_TREE},
	{"magic", BAD_TREE, SURF, E_TREE},
	{"header_format", BAD_TREE, SURF, E_TREE},
	{"too_many_nodes", BAD_TREE, SURF, E_TREE},
	{"truncated", BAD_TREE, SURF, E_TREE},
	{"trailing", BAD_TREE, SURF, E_TREE},
	{"record_len", BAD_TREE, SURF, E_TREE},
	{"id_order", BAD_TREE, SURF, E_TREE},
	{"role", BAD_TREE, SURF, E_TREE},
	{"record_flags", BAD_TREE, SURF, E_TREE},
	{"state_order", BAD_TREE, SURF, E_TREE},
	{"synthetic", BAD_TREE, SURF, E_TREE},
	{"confidence", BAD_TREE, SURF, E_TREE},
	{"unknown_property", BAD_TREE, SURF, E_TREE},
	{"bad_utf8", BAD_TREE, SURF, E_TREE},
	{"nul_in_name", BAD_TREE, SURF, E_TREE},
	{"empty_key", BAD_TREE, SURF, E_TREE},
	{"duplicate_key", BAD_TREE, SURF, E_TREE},
	{"dangling", BAD_TREE, SURF, E_TREE},
	{"two_parents", BAD_TREE, SURF, E_TREE},
	{"root_is_child", BAD_TREE, SURF, E_TREE},
	{"cycle", BAD_TREE, SURF, E_TREE},
	{"no_surface", BAD_NO_SURFACE, SURF, E_SURFACE},
	{"exists", BAD_EXISTS, "vitrin_semantic_manager_v1",
		VITRIN_SEMANTIC_MANAGER_V1_ERROR_SURFACE_EXISTS},
};

/* The malformed payload for `name`: one rule broken, the rest of it a
 * well-formed tree, so the case names the rule the shim refused. */
static void bad_payload(const char *name, struct tb *t) {
	static const uint32_t one_kid[] = {2};
	static const uint32_t kids23[] = {2, 3};
	static const uint32_t bad_order[] = {3, 1};
	static const uint32_t synthetic[] = {STATE_SYNTHETIC};
	static const uint32_t to_three[] = {3};
	static const uint32_t to_two[] = {2};
	static const uint32_t to_one[] = {1};
	if (strcmp(name, "magic") == 0) {
		tree_window(t, "x", false);
		t->p[0] = 'X';
	} else if (strcmp(name, "header_format") == 0) {
		tree_window(t, "x", false);
		tb_patch(t, 4, 2);
	} else if (strcmp(name, "too_many_nodes") == 0) {
		tb_header(t, 1, 65537, 1);
		for (int i = 0; i < 16; i++) {
			tb_u32(t, 0);
		}
	} else if (strcmp(name, "truncated") == 0) {
		tree_window(t, "x", false);
		t->len -= 3;
	} else if (strcmp(name, "trailing") == 0) {
		tree_window(t, "x", false);
		tb_u32(t, 0);
	} else if (strcmp(name, "record_len") == 0) {
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .len_skew = 4});
		tb_u32(t, 0);
	} else if (strcmp(name, "id_order") == 0) {
		tb_header(t, 1, 2, 2);
		tb_node(t, &(struct node){.id = 2, .role = ROLE_WINDOW, .n_kids = 1, .kids = to_one});
		tb_node(t, &(struct node){.id = 1, .role = ROLE_LABEL});
	} else if (strcmp(name, "role") == 0) {
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = 99999});
	} else if (strcmp(name, "record_flags") == 0) {
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .x = 5});
	} else if (strcmp(name, "state_order") == 0) {
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_states = 2,
				   .states = bad_order});
	} else if (strcmp(name, "synthetic") == 0) {
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_states = 1,
				   .states = synthetic});
	} else if (strcmp(name, "confidence") == 0) {
		const struct prop p[] = {{PROP_CONFIDENCE, "\x50", 1}};
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_props = 1, .props = p});
	} else if (strcmp(name, "unknown_property") == 0) {
		const struct prop p[] = {{4, "x", 1}};
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_props = 1, .props = p});
	} else if (strcmp(name, "bad_utf8") == 0) {
		const struct prop p[] = {{PROP_NAME, "a\xc0\xafz", 4}};
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_props = 1, .props = p});
	} else if (strcmp(name, "nul_in_name") == 0) {
		const struct prop p[] = {{PROP_NAME, "a\0b", 3}};
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_props = 1, .props = p});
	} else if (strcmp(name, "empty_key") == 0) {
		/* len 0 means strlen in this builder, and strlen("") is 0: the
		 * one property whose bytes are empty. */
		const struct prop p[] = {{PROP_SOURCE_KEY, "", 0}};
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_props = 1, .props = p});
	} else if (strcmp(name, "duplicate_key") == 0) {
		const struct prop k[] = {{PROP_SOURCE_KEY, "same", 0}};
		tb_header(t, 1, 3, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_kids = 2, .kids = kids23});
		tb_node(t, &(struct node){.id = 2, .role = ROLE_BUTTON, .n_props = 1, .props = k});
		tb_node(t, &(struct node){.id = 3, .role = ROLE_BUTTON, .n_props = 1, .props = k});
	} else if (strcmp(name, "dangling") == 0) {
		tb_header(t, 1, 1, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_kids = 1, .kids = one_kid});
	} else if (strcmp(name, "two_parents") == 0) {
		tb_header(t, 1, 3, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_kids = 2, .kids = kids23});
		tb_node(t, &(struct node){.id = 2, .role = ROLE_LABEL, .n_kids = 1, .kids = to_three});
		tb_node(t, &(struct node){.id = 3, .role = ROLE_LABEL});
	} else if (strcmp(name, "root_is_child") == 0) {
		tb_header(t, 1, 2, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .n_kids = 1, .kids = to_two});
		tb_node(t, &(struct node){.id = 2, .role = ROLE_LABEL, .n_kids = 1, .kids = to_one});
	} else if (strcmp(name, "cycle") == 0) {
		/* Every node but the root has one parent, so only the walk from
		 * the root finds that 2 and 3 are a loop nothing reaches. */
		tb_header(t, 1, 3, 1);
		tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW});
		tb_node(t, &(struct node){.id = 2, .role = ROLE_LABEL, .n_kids = 1, .kids = to_three});
		tb_node(t, &(struct node){.id = 3, .role = ROLE_LABEL, .n_kids = 1, .kids = to_two});
	} else {
		fprintf(stderr, "semantic-client: no payload for %s\n", name);
		exit(2);
	}
}

/* The bad request is sent: true when the shim answered with the protocol error
 * the case wants. Ends the connection. */
static bool refused(struct app *a, const char *name, const char *want_iface, uint32_t want_code) {
	wl_display_roundtrip(a->display);
	const struct wl_interface *iface = NULL;
	uint32_t id = 0;
	uint32_t code = 0;
	int err = wl_display_get_error(a->display);
	if (err == EPROTO) {
		code = wl_display_get_protocol_error(a->display, &iface, &id);
	}
	const char *got = iface != NULL ? iface->name : (err ? "connection_error" : "none");
	bool ok = err == EPROTO && iface != NULL && strcmp(iface->name, want_iface) == 0 &&
		code == want_code;
	say("BAD name=%s want=%s:%u got=%s:%u result=%s", name, want_iface, want_code, got, code,
		ok ? "ok" : "wrong");
	wl_display_disconnect(a->display);
	return ok;
}

/* One case on a connection of its own. */
static bool run_bad(const struct bad_case *c) {
	struct app a;
	if (!connect_app(&a, 2) || !configure_app(&a)) {
		say("BAD name=%s result=wrong got=no_connection", c->name);
		return false;
	}
	/* Mapped first, with no object, so the surface is the front toplevel's
	 * when the bad request arrives: a refused tree on the front surface is
	 * the case where relaying it would matter. */
	attach_new(&a);
	if (!commit_and_wait(&a)) {
		say("BAD name=%s result=wrong got=error_before_request", c->name);
		return false;
	}
	get_semantic(&a);
	struct tb t = {0};
	int fd = -1;
	uint32_t size = 0, format = VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1;
	switch (c->kind) {
	case BAD_TREE:
		bad_payload(c->name, &t);
		fd = memfd_with(t.p, t.len, true);
		size = (uint32_t)t.len;
		break;
	case BAD_FORMAT:
		tree_window(&t, "x", false);
		fd = memfd_with(t.p, t.len, true);
		size = (uint32_t)t.len;
		format = 2;
		break;
	case BAD_UNSEALED:
		tree_window(&t, "x", false);
		fd = memfd_with(t.p, t.len, false);
		size = (uint32_t)t.len;
		break;
	case BAD_SHORT:
		tree_window(&t, "x", false);
		fd = memfd_with(t.p, t.len, true);
		size = (uint32_t)t.len + 64;
		break;
	case BAD_NOT_MEMFD:
		fd = open("/dev/null", O_RDONLY | O_CLOEXEC);
		size = 16;
		break;
	case BAD_TOO_LARGE: {
		/* A sealed memfd that does hold `size` bytes, sparse, so the only
		 * rule broken is the 16 MiB bound. */
		size = 16u * 1024u * 1024u + 1u;
		fd = memfd_create("semantic-client-big", MFD_CLOEXEC | MFD_ALLOW_SEALING);
		if (fd < 0 || ftruncate(fd, size) != 0 ||
				fcntl(fd, F_ADD_SEALS, F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE) != 0) {
			perror("too_large memfd");
			exit(2);
		}
		break;
	}
	case BAD_NO_SURFACE:
		/* A good tree, on an object that outlived its surface. The surface's
		 * role objects go first, as xdg-shell requires. */
		tree_window(&t, "x", false);
		fd = memfd_with(t.p, t.len, true);
		size = (uint32_t)t.len;
		xdg_toplevel_destroy(a.toplevel);
		xdg_surface_destroy(a.xdg_surface);
		wl_surface_destroy(a.surface);
		a.surface = NULL;
		break;
	case BAD_EXISTS:
		vitrin_semantic_manager_v1_get_semantic_surface(a.manager, a.surface);
		break;
	}
	if (fd >= 0) {
		vitrin_semantic_surface_v1_set_tree(a.semantic, fd, size, format);
		close(fd);
	}
	free(t.p);
	if (a.surface != NULL) {
		wl_surface_commit(a.surface);
	}
	return refused(&a, c->name, c->want_iface, c->want_code);
}

/* After every bad case: a good tree, then its destroy. That the shim relays
 * these is the evidence that it outlived every refusal before it. */
static int run_good_after(void) {
	struct app a;
	if (!connect_app(&a, 2)) {
		return 1;
	}
	get_semantic(&a);
	if (!configure_app(&a)) {
		return 1;
	}
	struct tb t = {0};
	tree_window(&t, "survived", false);
	set_tree(&a, &t);
	attach_new(&a);
	if (!commit_and_wait(&a)) {
		say("FAIL good: connection error %d", wl_display_get_error(a.display));
		return 1;
	}
	say("GOOD digest=%016llx size=%zu", (unsigned long long)fnv1a(t.p, t.len), t.len);
	vitrin_semantic_surface_v1_destroy(a.semantic);
	if (!commit_and_wait(&a)) {
		say("FAIL empty: connection error %d", wl_display_get_error(a.display));
		return 1;
	}
	say("EMPTY digest=%016llx", (unsigned long long)fnv1a(empty_tree, sizeof(empty_tree)));
	free(t.p);
	wl_display_disconnect(a.display);
	return 0;
}

static int run_bad_all(void) {
	size_t n = sizeof(bad_cases) / sizeof(bad_cases[0]);
	size_t ok = 0;
	for (size_t i = 0; i < n; i++) {
		ok += run_bad(&bad_cases[i]);
	}
	int rc = run_good_after();
	say("SUMMARY status=%s bad_cases=%zu refused_as_wanted=%zu",
		rc == 0 && ok == n ? "done" : "wrong", n, ok);
	return rc == 0 && ok == n ? 0 : 1;
}

/* ==== --rows and --rows-bad (P2.5.7) ================================= */

#define LIST_ROWS 10000u
#define ROWS_DRAWN 5u

/* A u32 property's value, in a buffer of its own that lives to the end. */
static struct prop u32_prop(uint32_t id, uint32_t v, char bytes[4]) {
	for (int i = 0; i < 4; i++) {
		bytes[i] = (char)(v >> (8 * i) & 0xff);
	}
	return (struct prop){id, bytes, 4};
}

/* The list `key` as node `id`, its `n` rows from `first` on as the nodes after
 * it. Drawn rows have bounds, and handed-over ones have none. */
static void tb_list(struct tb *t, uint32_t id, const char *key, uint32_t first, uint32_t n,
		bool drawn) {
	uint32_t kids[16];
	char total[4];
	for (uint32_t i = 0; i < n; i++) {
		kids[i] = id + 1 + i;
	}
	const struct prop list_props[] = {u32_prop(PROP_SIZE_OF_SET, LIST_ROWS, total),
		{PROP_SOURCE_KEY, key, 0}};
	tb_node(t, &(struct node){.id = id, .role = ROLE_LIST, .flags = drawn, .w = drawn ? 400 : 0,
			   .h = drawn ? 300 : 0, .n_kids = n, .kids = kids, .n_props = 2,
			   .props = list_props});
	for (uint32_t i = 0; i < n; i++) {
		char name[32], row_key[32], position[4];
		snprintf(name, sizeof(name), "Row %u", first + i);
		snprintf(row_key, sizeof(row_key), "row-%u", first + i);
		const struct prop row_props[] = {{PROP_NAME, name, 0},
			u32_prop(PROP_POSITION_IN_SET, first + i, position),
			{PROP_SOURCE_KEY, row_key, 0}};
		tb_node(t, &(struct node){.id = id + 1 + i, .role = ROLE_LIST_ITEM, .flags = drawn,
				   .y = drawn ? (int32_t)(20 * i) : 0, .w = drawn ? 400 : 0,
				   .h = drawn ? 20 : 0, .n_props = 3, .props = row_props});
	}
}

/* The window's own tree: a list that draws its rows from `first` on. */
static void tree_with_list(struct tb *t, uint32_t first) {
	static const uint32_t list[] = {2};
	tb_header(t, 1, 2 + ROWS_DRAWN, 1);
	tb_node(t, &(struct node){.id = 1, .role = ROLE_WINDOW, .flags = 1, .w = 400, .h = 300,
			   .n_kids = 1, .kids = list});
	tb_list(t, 2, "list", first, ROWS_DRAWN, true);
}

/* A good answer: rows `first` to `first + n - 1` of the list. */
static void tree_of_rows(struct tb *t, uint32_t first, uint32_t n) {
	tb_header(t, 1, 1 + n, 1);
	tb_list(t, 1, "list", first, n, false);
}

static void set_rows(struct app *a, uint32_t serial, const uint8_t *p, size_t len) {
	int fd = memfd_with(p, len, true);
	vitrin_semantic_surface_v1_set_rows(a->semantic, serial, fd, (uint32_t)len,
		VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1);
	close(fd);
}

/* Wait until `n` asks are in, and say what they are. */
static bool wait_for_asks(struct app *a, int n) {
	for (int64_t end = now_ms() + FRAME_TIMEOUT_MS; a->n_asked < n && now_ms() < end;) {
		if (!dispatch_until(a, NULL, 20)) {
			return false;
		}
	}
	for (int i = 0; i < a->n_asked; i++) {
		say("ASKED serial=%u key=%s first=%u count=%u", a->asked[i].serial, a->asked[i].key,
			a->asked[i].first, a->asked[i].count);
	}
	return a->n_asked == n;
}

/* Map a window whose tree has the list, and wait until `n` asks are in. */
static bool map_list_and_wait(struct app *a, int n) {
	if (!connect_app(a, 2)) {
		return false;
	}
	get_semantic(a);
	if (!configure_app(a)) {
		return false;
	}
	struct tb t = {0};
	tree_with_list(&t, 0);
	set_tree(a, &t);
	free(t.p);
	attach_new(a);
	return commit_and_wait(a) && wait_for_asks(a, n);
}

static void answer(struct app *a, const struct asked *k, uint32_t n) {
	struct tb t = {0};
	tree_of_rows(&t, k->first, n);
	set_rows(a, k->serial, t.p, t.len);
	say("ROWS serial=%u digest=%016llx", k->serial, (unsigned long long)fnv1a(t.p, t.len));
	free(t.p);
}

static int run_rows(void) {
	struct app a;
	if (!map_list_and_wait(&a, 4)) {
		say("FAIL rows: %d asks arrived, connection error %d", a.n_asked,
			a.display != NULL ? wl_display_get_error(a.display) : -1);
		return 1;
	}
	/* Nothing on screen moves for any of this: no buffer, no commit. */
	answer(&a, &a.asked[2], 2); /* the list ends before the fifth */
	set_rows(&a, a.asked[1].serial, empty_tree, sizeof(empty_tree));
	say("NONE serial=%u", a.asked[1].serial);
	answer(&a, &a.asked[0], 3);
	if (!dispatch_until(&a, NULL, SETTLE_MS)) {
		say("FAIL rows: a good answer was refused: %d", wl_display_get_error(a.display));
		return 1;
	}

	/* A second window comes to the front, with the fourth ask still open. */
	struct app b = a;
	b.semantic = NULL;
	b.configured = false;
	make_window(&b);
	if (!configure_app(&b)) {
		return 1;
	}
	attach_new(&b);
	if (!commit_and_wait(&b)) {
		return 1;
	}
	answer(&a, &a.asked[3], 1);
	say("LATE serial=%u", a.asked[3].serial);
	if (wl_display_roundtrip(a.display) < 0) {
		say("FAIL rows: a late answer was refused: %d", wl_display_get_error(a.display));
		return 1;
	}
	wl_display_disconnect(a.display);

	/* An object destroyed with its asks open owes nothing. */
	if (!map_list_and_wait(&a, 4)) {
		return 1;
	}
	vitrin_semantic_surface_v1_destroy(a.semantic);
	if (!commit_and_wait(&a)) {
		say("FAIL rows: the destroy was refused: %d", wl_display_get_error(a.display));
		return 1;
	}
	say("SUMMARY status=done");
	wl_display_disconnect(a.display);
	return 0;
}

/* A second window, whose list has the same name, comes to the front while a
 * frame of the first is still on its way: the core has the first one's tree. */
static int run_rows_front(void) {
	struct app a;
	if (!map_list_and_wait(&a, 1)) {
		return 1;
	}
	attach_new(&a);
	wl_surface_commit(a.surface);
	if (!dispatch_until(&a, NULL, SETTLE_MS)) {
		return 1;
	}
	struct app b = a;
	b.semantic = NULL;
	b.configured = false;
	b.n_asked = 0;
	make_window(&b);
	get_semantic(&b);
	if (!configure_app(&b)) {
		return 1;
	}
	struct tb t = {0};
	tree_with_list(&t, 50);
	set_tree(&b, &t);
	free(t.p);
	attach_new(&b);
	if (!commit_and_wait(&b) || !wait_for_asks(&b, 1)) {
		say("FAIL rows-front: %d asks of the second window", b.n_asked);
		return 1;
	}
	answer(&b, &b.asked[0], b.asked[0].count);
	if (!dispatch_until(&b, NULL, SETTLE_MS)) {
		return 1;
	}
	say("SUMMARY status=done");
	wl_display_disconnect(a.display);
	return 0;
}

/* docs/protocol/15-vitrin-semantic-v1-conformance.md's cases 28 to 35 by their
 * names there, then more of the same rules. All of the surface's errors. */
static const struct {
	const char *name;
	uint32_t want_code;
} bad_rows[] = {
	{"rows-unasked", VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_SERIAL},
	{"rows-twice", VITRIN_SEMANTIC_SURFACE_V1_ERROR_INVALID_SERIAL},
	{"rows-bounds", E_TREE},
	{"rows-too-many", E_TREE},
	{"rows-gap", E_TREE},
	{"rows-wrong-root", E_TREE},
	{"rows-not-a-row", E_TREE},
	{"rows-over-16mib", E_TREE},
	{"rows-format", E_FORMAT},
	{"rows-unsealed", E_FD},
	{"rows-no-position", E_TREE},
	{"tree-position-short", E_TREE},
	{"tree-omitted-zero", E_TREE},
};

/* The answer of case `name`, for rows 5 to 7 of the list. */
static void bad_answer(struct tb *t, const char *name) {
	static const uint32_t two[] = {2}, two_three[] = {2, 3};
	char five[4], seven[4], zero[4];
	const struct prop key[] = {{PROP_SOURCE_KEY, "list", 0}};
	const struct prop at5[] = {u32_prop(PROP_POSITION_IN_SET, 5, five)};
	const struct prop at7[] = {u32_prop(PROP_POSITION_IN_SET, 7, seven)};
	const struct prop short_position[] = {{PROP_POSITION_IN_SET, five, 3}};
	const struct prop none_omitted[] = {u32_prop(PROP_CHILDREN_OMITTED, 0, zero)};
	const struct node list = {.id = 1, .role = ROLE_LIST, .n_kids = 1, .kids = two,
		.n_props = 1, .props = key};
	const struct node row = {.id = 2, .role = ROLE_LIST_ITEM, .n_props = 1, .props = at5};
	struct node root = list, kid = row;
	if (strcmp(name, "rows-too-many") == 0) {
		tree_of_rows(t, 5, 4);
		return;
	}
	if (strcmp(name, "rows-wrong-root") == 0) {
		tb_header(t, 1, 4, 1);
		tb_list(t, 1, "other", 5, 3, false);
		return;
	}
	if (strcmp(name, "rows-gap") == 0) {
		root.n_kids = 2;
		root.kids = two_three;
		tb_header(t, 1, 3, 1);
		tb_node(t, &root);
		tb_node(t, &kid);
		tb_node(t, &(struct node){.id = 3, .role = ROLE_LIST_ITEM, .n_props = 1, .props = at7});
		return;
	}
	if (strcmp(name, "rows-bounds") == 0) {
		kid.flags = 1;
		kid.w = 400;
		kid.h = 20;
	} else if (strcmp(name, "rows-not-a-row") == 0) {
		kid.role = ROLE_BUTTON;
	} else if (strcmp(name, "rows-no-position") == 0) {
		kid.n_props = 0;
	} else if (strcmp(name, "tree-position-short") == 0) {
		kid.props = short_position;
	} else if (strcmp(name, "tree-omitted-zero") == 0) {
		kid.props = none_omitted;
	} else {
		tree_of_rows(t, 5, 3);
		if (strcmp(name, "rows-over-16mib") == 0) {
			static uint8_t zeros[16u * 1024u * 1024u + 1u];
			tb_put(t, zeros, sizeof(zeros) - t->len);
		}
		return;
	}
	tb_header(t, 1, 2, 1);
	tb_node(t, &root);
	tb_node(t, &kid);
}

static bool run_bad_rows(const char *name, uint32_t want_code) {
	struct app a;
	if (!map_list_and_wait(&a, 1)) {
		say("BAD name=%s result=wrong got=not_asked", name);
		return false;
	}
	uint32_t serial = a.asked[0].serial;
	struct tb t = {0};
	bad_answer(&t, name);
	if (strncmp(name, "tree-", 5) == 0) {
		set_tree(&a, &t);
	} else if (strcmp(name, "rows-unsealed") == 0 || strcmp(name, "rows-format") == 0) {
		bool sealed = strcmp(name, "rows-format") == 0;
		int fd = memfd_with(t.p, t.len, sealed);
		vitrin_semantic_surface_v1_set_rows(a.semantic, serial, fd, (uint32_t)t.len,
			sealed ? 2 : VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1);
		close(fd);
	} else {
		if (strcmp(name, "rows-twice") == 0) {
			set_rows(&a, serial, t.p, t.len);
		}
		set_rows(&a, strcmp(name, "rows-unasked") == 0 ? serial + 1 : serial, t.p, t.len);
	}
	free(t.p);
	return refused(&a, name, SURF, want_code);
}

static int run_rows_bad(void) {
	size_t n = sizeof(bad_rows) / sizeof(bad_rows[0]);
	size_t ok = 0;
	for (size_t i = 0; i < n; i++) {
		ok += run_bad_rows(bad_rows[i].name, bad_rows[i].want_code);
	}
	struct app a;
	bool survived = map_list_and_wait(&a, 1);
	if (survived) {
		answer(&a, &a.asked[0], a.asked[0].count);
		survived = dispatch_until(&a, NULL, SETTLE_MS);
		wl_display_disconnect(a.display);
	}
	say("SUMMARY status=%s bad_cases=%zu refused_as_wanted=%zu",
		survived && ok == n ? "done" : "wrong", n, ok);
	return survived && ok == n ? 0 : 1;
}

static const struct {
	const char *name;
	int (*run)(void);
} modes[] = {
	{"--sequence", run_sequence},
	{"--bad", run_bad_all},
	{"--rows", run_rows},
	{"--rows-front", run_rows_front},
	{"--rows-bad", run_rows_bad},
};
#define N_MODES (sizeof(modes) / sizeof(modes[0]))

static int usage(void) {
	fprintf(stderr, "usage: semantic-client --sequence|--bad|--rows|--rows-front|--rows-bad "
		"[--out FILE]\n");
	return 2;
}

int main(int argc, char **argv) {
	int (*run)(void) = NULL;
	const char *out = NULL;
	for (int i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--out") == 0 && i + 1 < argc) {
			out = argv[++i];
			continue;
		}
		size_t m = 0;
		while (m < N_MODES && strcmp(argv[i], modes[m].name) != 0) {
			m++;
		}
		if (m == N_MODES) {
			return usage();
		}
		run = modes[m].run;
	}
	if (run == NULL) {
		return usage();
	}
	g_out = out != NULL ? fopen(out, "w") : stdout;
	if (g_out == NULL) {
		perror(out);
		return 2;
	}
	int rc = run();
	if (g_out != stdout) {
		fclose(g_out);
	}
	return rc;
}
