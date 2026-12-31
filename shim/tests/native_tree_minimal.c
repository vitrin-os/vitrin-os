/* native_tree_minimal.c -- a vitrin-semantic-v1 client written ONLY from
 * docs/protocol/15-vitrin-semantic-v1-conformance.md and the XML (P2.5.6): the
 * evidence that the two are enough. It shares no code with examples/native-demo/
 * or tests/semantic_client.c, and meson holds it to at most 300 lines.
 * SPDX-License-Identifier: MPL-2.0
 * Contract (tests/acceptance/native_tree.sh's header): --sequence --out FILE runs
 * seven commits; --bad --out FILE runs the page's 28 set_tree cases (section 3),
 * then a good tree and its destroy. Digests: FNV-1a 64 of the payload. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include "vitrin-semantic-v1-client-protocol.h"
#include "xdg-shell-client-protocol.h"

#pragma GCC diagnostic ignored "-Wunused-parameter" /* Wayland listener signatures */
enum { W = 400, H = 300 };
#define SEALS (F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE)
#define CANONICAL VITRIN_SEMANTIC_SURFACE_V1_FORMAT_CANONICAL_V1

__attribute__((noreturn)) static void die(const char *why) { perror(why); exit(1); }

/* ---- the payload, page section 2 ---------------------------------------- */
struct buf { uint8_t *p; size_t n, cap; };
static void put(struct buf *b, const void *v, size_t n) {
	if (b->n + n > b->cap && !(b->p = realloc(b->p, b->cap = 2 * (b->n + n)))) die("out of memory");
	memcpy(b->p + b->n, v, n);
	b->n += n;
}
static void u32(struct buf *b, uint32_t v) {
	put(b, (uint8_t[4]){ v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff, v >> 24 }, 4);
}

struct prop { uint32_t id, len; const void *v; };
struct node {
	uint32_t id, role, flags; int32_t x, y; uint32_t w, h;
	uint32_t ns, st[2], nc, ch[1], np; struct prop pr[3];
};

/* The header, then each record in the order given (ascending, unless a case breaks it). */
static void encode(struct buf *b, const struct node *n, uint32_t count, uint32_t root) {
	put(b, "VTRE", 4); u32(b, 1); u32(b, count); u32(b, root);
	for (const struct node *e = n + count; n < e; n++) {
		uint32_t len = 40 + 4 * (n->ns + n->nc);
		for (uint32_t k = 0; k < n->np; k++) len += 8 + n->pr[k].len;
		u32(b, len); u32(b, n->id); u32(b, n->role); u32(b, n->flags);
		u32(b, (uint32_t)n->x); u32(b, (uint32_t)n->y); u32(b, n->w); u32(b, n->h);
		u32(b, n->ns); for (uint32_t k = 0; k < n->ns; k++) u32(b, n->st[k]);
		u32(b, n->nc); for (uint32_t k = 0; k < n->nc; k++) u32(b, n->ch[k]);
		u32(b, n->np); for (uint32_t k = 0; k < n->np; k++)
			u32(b, n->pr[k].id), u32(b, n->pr[k].len), put(b, n->pr[k].v, n->pr[k].len);
	}
}

static unsigned long long fnv(const struct buf *b) {
	uint64_t h = 0xcbf29ce484222325ull;
	for (size_t i = 0; i < b->n; i++) h = (h ^ b->p[i]) * 0x100000001b3ull;
	return h;
}

/* The reference tree B: a window (1) whose one child is a button (2). */
static struct node B[2];
static void reference_tree(void) {
	B[0] = (struct node){ .id = 1, .role = 133, .flags = 1, .w = W, .h = H, .nc = 1, .ch = { 2 },
		.np = 2, .pr = { { 1, 4, "Form" }, { 0x8001, 1, "a" } } };
	B[1] = (struct node){ .id = 2, .role = 18, .flags = 1, .x = 10, .y = 20, .w = 80, .h = 30,
		.np = 2, .pr = { { 1, 2, "OK" }, { 0x8001, 1, "b" } } };
}

/* A memfd holding the bytes, sealed as asked (page section 1, step 5). */
static int memfd(const struct buf *b, unsigned seals) {
	int fd = memfd_create("tree", MFD_CLOEXEC | MFD_ALLOW_SEALING);
	for (ssize_t w = 0, off = 0; off < (ssize_t)b->n; off += w)
		if (fd < 0 || (w = write(fd, b->p + off, b->n - (size_t)off)) <= 0) die("memfd");
	if (seals && fcntl(fd, F_ADD_SEALS, seals) != 0) die("F_ADD_SEALS");
	return fd;
}

/* ---- one connection: globals, a toplevel, the semantic object ----------- */
static struct {
	struct wl_display *d; struct wl_compositor *comp; struct wl_shm *shm;
	struct xdg_wm_base *wm; struct vitrin_semantic_manager_v1 *mgr;
	struct wl_surface *s; struct xdg_surface *xs; struct xdg_toplevel *top;
	struct vitrin_semantic_surface_v1 *sem; int configured, drew;
} C;

static void global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t v) {
	if (!strcmp(iface, wl_compositor_interface.name))
		C.comp = wl_registry_bind(r, name, &wl_compositor_interface, v < 4 ? v : 4);
	else if (!strcmp(iface, wl_shm_interface.name))
		C.shm = wl_registry_bind(r, name, &wl_shm_interface, 1);
	else if (!strcmp(iface, xdg_wm_base_interface.name))
		C.wm = wl_registry_bind(r, name, &xdg_wm_base_interface, 1);
	else if (!strcmp(iface, vitrin_semantic_manager_v1_interface.name))
		C.mgr = wl_registry_bind(r, name, &vitrin_semantic_manager_v1_interface, 1);
}
static void global_remove(void *d, struct wl_registry *r, uint32_t name) {}
static void ping(void *d, struct xdg_wm_base *wm, uint32_t serial) { xdg_wm_base_pong(wm, serial); }
static void xs_configure(void *d, struct xdg_surface *xs, uint32_t serial) {
	xdg_surface_ack_configure(xs, serial), C.configured = 1;
}
static void top_conf(void *d, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *a) {}
static void top_close(void *d, struct xdg_toplevel *t) {}
static void done(void *d, struct wl_callback *f, uint32_t t) { C.drew = 1; wl_callback_destroy(f); }
static const struct wl_registry_listener registry_l = { global, global_remove };
static const struct xdg_wm_base_listener wm_l = { .ping = ping };
static const struct xdg_surface_listener xs_l = { .configure = xs_configure };
static const struct xdg_toplevel_listener top_l = { .configure = top_conf, .close = top_close };
static const struct wl_callback_listener frame_l = { .done = done };

/* The page's steps 1 to 3: bind, a configured (unmapped) toplevel, its semantic object. */
static void connect_window(void) {
	memset(&C, 0, sizeof(C));
	if (!(C.d = wl_display_connect(NULL))) die("cannot connect to the shim");
	wl_registry_add_listener(wl_display_get_registry(C.d), &registry_l, NULL);
	wl_display_roundtrip(C.d);
	if (!C.comp || !C.shm || !C.wm || !C.mgr) die("a global is missing");
	xdg_wm_base_add_listener(C.wm, &wm_l, NULL);
	C.s = wl_compositor_create_surface(C.comp);
	xdg_surface_add_listener(C.xs = xdg_wm_base_get_xdg_surface(C.wm, C.s), &xs_l, NULL);
	xdg_toplevel_add_listener(C.top = xdg_surface_get_toplevel(C.xs), &top_l, NULL);
	C.sem = vitrin_semantic_manager_v1_get_semantic_surface(C.mgr, C.s);
	wl_surface_commit(C.s);
	while (!C.configured) if (wl_display_dispatch(C.d) < 0) die("the shim closed the connection");
}

static struct wl_buffer *pixels(uint32_t colour) {
	size_t n = (size_t)W * H * 4;
	int fd = memfd_create("pixels", MFD_CLOEXEC);
	uint32_t *px = fd < 0 || ftruncate(fd, (off_t)n) ? MAP_FAILED
		: mmap(NULL, n, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (px == MAP_FAILED) die("pixels");
	for (size_t i = 0; i < n / 4; i++) px[i] = colour;
	munmap(px, n);
	struct wl_shm_pool *pool = wl_shm_create_pool(C.shm, fd, (int32_t)n);
	struct wl_buffer *b = wl_shm_pool_create_buffer(pool, 0, W, H, W * 4, WL_SHM_FORMAT_XRGB8888);
	wl_shm_pool_destroy(pool), close(fd);
	return b;
}

static void set_tree(const struct buf *t) {
	int fd = memfd(t, SEALS);
	vitrin_semantic_surface_v1_set_tree(C.sem, fd, (uint32_t)t->n, CANONICAL), close(fd);
}

/* Commit, with a buffer or not, and wait for that commit's frame callback.
 * A shim relays at most one tree per commit (page 15): a tree that the next
 * commit overtakes before the shim's frame goes upstream may never reach the
 * core, so a client that wants every tree seen paces itself this way. */
static void commit(struct wl_buffer *b) {
	if (b) wl_surface_attach(C.s, b, 0, 0), wl_surface_damage_buffer(C.s, 0, 0, W, H);
	C.drew = 0;
	wl_callback_add_listener(wl_surface_frame(C.s), &frame_l, NULL);
	wl_surface_commit(C.s);
	while (!C.drew) if (wl_display_dispatch(C.d) < 0) die("the shim closed the connection");
}

/* ---- --sequence --------------------------------------------------------- */
static int sequence(FILE *out) {
	struct buf t0 = { 0 }, t1 = { 0 }, t2 = { 0 }, deep = { 0 }, empty = { 0 };
	struct node n[2];
	encode(&t0, B, 2, 1);
	memcpy(n, B, sizeof(n)); n[1].pr[0] = (struct prop){ 1, 2, "Go" };
	encode(&t1, n, 2, 1);
	n[1].ns = 1; n[1].st[0] = 0; /* focused */
	encode(&t2, n, 2, 1);
	struct node *chain = calloc(65536, sizeof(*chain));
	for (uint32_t i = 0; i < 65536; i++)
		chain[i] = (struct node){ .id = i + 1, .role = i ? 0 : 133, .nc = i < 65535, .ch = { i + 2 } };
	encode(&deep, chain, 65536, 1);
	encode(&empty, NULL, 0, 0);
	connect_window();
	struct wl_buffer *a = pixels(0x00336699), *b = pixels(0x00996633);
	struct { const char *name; struct buf *tree; struct wl_buffer *px; int push; } s[] = {
		{ "t0", &t0, a, 1 }, { "t0-again", &t0, NULL, 0 }, { "t1", &t1, b, 1 },
		{ "t2-tree-only", &t2, NULL, 1 }, { "pixels-only", NULL, a, 0 },
		{ "deep", &deep, NULL, 1 }, { "destroy", NULL, NULL, 1 },
	};
	const struct buf *current = NULL;
	for (int i = 0; i < 7; i++) {
		if (i == 6) vitrin_semantic_surface_v1_destroy(C.sem), current = &empty;
		else if (s[i].tree) set_tree(current = s[i].tree);
		commit(s[i].px);
		fprintf(out, "STEP %d name=%s digest=%016llx push=%s\n", i + 1, s[i].name, fnv(current),
			s[i].push ? "yes" : "no");
	}
	wl_display_roundtrip(C.d), wl_display_disconnect(C.d);
	return fprintf(out, "SUMMARY status=done steps=7\n"), 1;
}

/* ---- --bad: the page's section 3, one connection per case --------------- */
static const struct { const char *name; int manager; uint32_t code; } BAD[28] = {
	{ "second-surface", 1, 0 }, { "format-zero", 0, 1 }, { "format-two", 0, 1 },
	{ "fd-pipe", 0, 2 }, { "fd-unsealed", 0, 2 }, { "fd-no-write-seal", 0, 2 }, { "fd-short", 0, 2 },
	{ "magic", 0, 3 }, { "header-format", 0, 3 }, { "over-16mib", 0, 3 }, { "trailing-byte", 0, 3 },
	{ "truncated", 0, 3 }, { "empty-with-root", 0, 3 }, { "root-unknown", 0, 3 },
	{ "ids-descending", 0, 3 }, { "cycle", 0, 3 }, { "unreachable", 0, 3 }, { "child-unknown", 0, 3 },
	{ "states-descending", 0, 3 }, { "state-unknown", 0, 3 }, { "role-unknown", 0, 3 },
	{ "name-not-utf8", 0, 3 }, { "name-too-long", 0, 3 }, { "property-unknown", 0, 3 },
	{ "confidence", 0, 3 }, { "key-duplicate", 0, 3 }, { "synthetic", 0, 3 },
	{ "surface-destroyed", 0, 0 },
};

/* Send case i's request on the window connect_window made. */
static void send_bad(int i) {
	static char long_name[4097];
	struct node n[2], *win = &n[0], *btn = &n[1];
	struct prop name = B[1].pr[0], key = B[1].pr[1], zero = { 4, 1, "" };
	uint32_t format = CANONICAL, seals = SEALS, count = 2, root = 1, extra = 0;
	struct buf t = { 0 };
	memcpy(n, B, sizeof(n));
	switch (i) {
	case 0: vitrin_semantic_manager_v1_get_semantic_surface(C.mgr, C.s); return;
	case 1: format = 0; break;
	case 2: format = 2; break;
	case 4: seals = 0; break;
	case 5: seals = F_SEAL_SHRINK | F_SEAL_GROW; break;
	case 6: extra = 1; break;
	case 12: count = 0; break;
	case 13: root = 3; break;
	case 14: n[0] = B[1]; n[1] = B[0]; break;
	case 15: btn->nc = 1; btn->ch[0] = 1; break;
	case 16: win->nc = 0; break;
	case 17: win->ch[0] = 3; break;
	case 18: btn->ns = 2; btn->st[0] = 1; btn->st[1] = 0; break;
	case 19: btn->ns = 1; btn->st[0] = 19; break;
	case 20: btn->role = 182; break;
	case 21: btn->pr[0] = (struct prop){ 1, 1, "\xff" }; break;
	case 22: memset(long_name, 'a', 4097); btn->pr[0] = (struct prop){ 1, 4097, long_name }; break;
	case 23: case 24: if (i == 24) zero.id = 0x8000;
		btn->np = 3; btn->pr[0] = name; btn->pr[1] = zero; btn->pr[2] = key; break;
	case 25: btn->pr[1].v = "a"; break;
	case 26: btn->ns = 1; btn->st[0] = 0x8001; break;
	case 27: xdg_toplevel_destroy(C.top), xdg_surface_destroy(C.xs), wl_surface_destroy(C.s); break;
	}
	encode(&t, n, count, root);
	if (i == 7) t.p[3] = 'X';                               /* VTRX */
	if (i == 8) t.p[4] = 2;                                 /* header format 2 */
	if (i == 9) while (t.n < 16u * 1024 * 1024 + 1) put(&t, "", 1);
	if (i == 10) put(&t, "", 1);
	if (i == 11) t.n--;
	int fd = -1, p[2];
	if (i != 3) fd = memfd(&t, seals);
	else if (pipe(p) || write(p[1], t.p, t.n) != (ssize_t)t.n || close(p[1])) die("pipe");
	else fd = p[0];
	vitrin_semantic_surface_v1_set_tree(C.sem, fd, (uint32_t)t.n + extra, format);
	close(fd), free(t.p);
}

static int bad(FILE *out) {
	int ok = 1;
	for (int i = 0; i < 28; i++) {
		connect_window(), send_bad(i), wl_display_roundtrip(C.d);
		const struct wl_interface *iface = NULL; uint32_t id = 0, code = 0;
		if (wl_display_get_error(C.d) == EPROTO) code = wl_display_get_protocol_error(C.d, &iface, &id);
		const char *got = iface ? iface->name : "none";
		const char *want = BAD[i].manager ? vitrin_semantic_manager_v1_interface.name
						  : vitrin_semantic_surface_v1_interface.name;
		int right = !strcmp(got, want) && code == BAD[i].code;
		ok &= right;
		fprintf(out, "BAD name=%s want=%s:%u got=%s:%u result=%s\n", BAD[i].name, want,
			BAD[i].code, got, code, right ? "ok" : "wrong");
		wl_display_disconnect(C.d);
	}
	/* Then one window that maps with B and stops describing itself. */
	struct buf good = { 0 }, empty = { 0 };
	encode(&good, B, 2, 1), encode(&empty, NULL, 0, 0);
	connect_window(), set_tree(&good), commit(pixels(0x00669933));
	fprintf(out, "GOOD digest=%016llx\n", fnv(&good));
	vitrin_semantic_surface_v1_destroy(C.sem), commit(NULL);
	fprintf(out, "EMPTY digest=%016llx\n", fnv(&empty));
	wl_display_roundtrip(C.d), wl_display_disconnect(C.d);
	return fprintf(out, ok ? "SUMMARY status=done\n" : "SUMMARY status=wrong\n"), ok;
}

int main(int argc, char **argv) {
	const char *mode = NULL, *path = NULL;
	for (int i = 1; i < argc; i++)
		if (!strcmp(argv[i], "--out") && i + 1 < argc) path = argv[++i]; else mode = argv[i];
	FILE *out = path ? fopen(path, "w") : stdout;
	if (!out || !mode) die("usage: native-tree-minimal --sequence|--bad [--out FILE]");
	setvbuf(out, NULL, _IOLBF, 0), reference_tree();
	int ok = !strcmp(mode, "--sequence") ? sequence(out) : !strcmp(mode, "--bad") ? bad(out) : 0;
	return fclose(out), ok ? 0 : 1;
}
