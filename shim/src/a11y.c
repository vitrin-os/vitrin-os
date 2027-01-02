/* a11y.c -- the in-shim AT-SPI2 collector (P2.1.4, issue #326).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * See a11y.h for what this is, why it is push rather than poll, and why a
 * signal can be applied while a walk is still in flight. This file is the
 * mechanism, in six parts:
 *
 *   1. the mirror: an open-addressed hash of nodes keyed by (bus, path),
 *      and a mark-and-sweep from the embedded roots that drops whatever a
 *      structural change made unreachable;
 *   2. reads: one async call per field, each answered into the node it was
 *      issued for if that node still exists;
 *   3. signals: the four Event.Object classes, applied from their payload
 *      when the payload fits the mirror and turned into a single-field
 *      refetch when it does not;
 *   4. the push: at most one per dispatch round, never mid-walk;
 *   5. the dump: the diagnostic the convergence test compares;
 *   6. the reveal: the one call that asks the app to do something.
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#include VITRIN_SD_BUS_H

#include <wlr/util/log.h>

#include "a11y.h"
#include "a11y_norm.h"
#include "server.h"

#define ATSPI_NULL_PATH "/org/a11y/atspi/null"
#define ATSPI_IFACE_ACCESSIBLE "org.a11y.atspi.Accessible"
#define ATSPI_IFACE_TEXT "org.a11y.atspi.Text"
#define ATSPI_IFACE_COMPONENT "org.a11y.atspi.Component"
#define ATSPI_IFACE_TABLE "org.a11y.atspi.Table"
#define ATSPI_IFACE_EVENT_OBJECT "org.a11y.atspi.Event.Object"
#define DBUS_IFACE_PROPERTIES "org.freedesktop.DBus.Properties"
/* U+FFFC OBJECT REPLACEMENT CHARACTER in UTF-8: a hypertext's stand-in for
 * an embedded child. */
#define OBJECT_REPLACEMENT "\xEF\xBF\xBC"
/* AtspiCoordType: relative to the toplevel window (a11y_norm.h says why
 * that is the surface's buffer space here). */
#define ATSPI_COORD_TYPE_WINDOW 1u
/* AtspiScrollType ANYWHERE: "scroll the object so that it is visible", by as
 * little as that takes, which side it comes in from being the app's choice.
 * The other six pin an edge, and scroll a node that is in view already. */
#define ATSPI_SCROLL_ANYWHERE 6u

/* A tree deeper than this is cut there, in the sweep and in the dump: an
 * app can hand back a cycle, and nothing here may recurse without end. */
#ifndef A11Y_MAX_DEPTH /* smaller in a11y-list-rows's shim (meson.build) */
#define A11Y_MAX_DEPTH 256
#endif

enum {
	HAVE_ROLE = 1u << 0,
	HAVE_STATES = 1u << 1,
	HAVE_NAME = 1u << 2,
	HAVE_DESC = 1u << 3,
	HAVE_IFACES = 1u << 4,
	HAVE_TEXT = 1u << 5,
	HAVE_KIDS = 1u << 6,
	HAVE_EXTENTS = 1u << 7,
};

/* AtspiStateType FOCUSED: an index into state_names, and into the mask. */
#define STATE_FOCUSED 12

struct a11y_ref {
	char *bus;
	char *path;
};

struct vitrin_a11y_node {
	char *bus, *path; /* the key */
	unsigned have;    /* HAVE_*: which fields hold a value read from the app */
	uint32_t role;
	uint32_t states[2];
	char *name, *desc;
	bool text_iface; /* implements org.a11y.atspi.Text */
	char *text;      /* NULL when !text_iface */
	bool text_cut;   /* the app's text goes on after `text` (TEXT PAST THE MIRROR) */
	bool text_new;   /* `text` or `text_cut` changed since `runs` was made of them */
	struct vitrin_text_runs runs; /* a long text's cuts, kept from push to push */
	bool component;  /* implements org.a11y.atspi.Component */
	bool extents_ok; /* GetExtents answered: implements Component, no error */
	int32_t ext[4];  /* x, y, width, height in window coordinates */
	struct a11y_ref *kids;
	size_t n_kids;
	/* HOW MANY ROWS (a11y.h): what a list, or a row of one, says of them, as
	 * a11y_norm.h names it; 0 where it says nothing. */
	uint32_t pos_in_set, set_size, item_count, n_rows;
	bool markup;
	bool says_alert; /* `xml-roles` names an alert (a11y_norm.h) */
	uint64_t counts_swept; /* the relayout sweep that last asked it as a row */
	bool table;      /* implements org.a11y.atspi.Table */
	/* A VERY LARGE LIST (a11y.h). */
	size_t unread;   /* children it has after `kids`, not read yet */
	size_t goal;     /* the part being read ends at this index */
	size_t next;     /* the next index to ask for */
	unsigned asked;  /* GetChildAtIndex calls not answered yet */
	bool distrust;   /* `kids` may be wrong whatever ChildCount says */
	struct a11y_ref *was; /* the list before it was read again: keeps its nodes */
	size_t n_was;
	bool mark;
	bool settle;     /* owes one state re-read after the next frame (a11y.h) */
	bool late;       /* owes the late re-read (a11y.h, LATE RE-READ) */
	uint64_t late_at; /* ... due then (CLOCK_MONOTONIC ms); 0 until first read */
	bool refreshing; /* a climb is re-reading it whole; cleared at its child list */
	bool rechecking; /* its child list is being re-read (a11y.h, SILENT REMOVALS) */
	bool retexting;  /* its text is being re-read (a11y.h, TEXT IN THE CHILDREN) */
	bool restate;    /* asked for its states on its way (a11y.h, STATES OF WHAT MOVED) */
	bool moving;     /* in transition: a sweep found it moved (a11y.h, IN TRANSITION) */
	unsigned still;  /* ... and sweeps since, in a row, that found it where it was */
};

#define TOMB ((struct vitrin_a11y_node *)1)

/* ---- part 1: the mirror --------------------------------------------------- */

static uint64_t fnv1a(uint64_t h, const char *s) {
	for (; *s != '\0'; s++) {
		h ^= (unsigned char)*s;
		h *= 1099511628211ull;
	}
	return h;
}

static uint64_t key_hash(const char *bus, const char *path) {
	uint64_t h = fnv1a(14695981039346656037ull, bus);
	h ^= 0xff;
	h *= 1099511628211ull;
	return fnv1a(h, path);
}

static struct vitrin_a11y_node *lookup(struct vitrin_a11y *a, const char *bus, const char *path) {
	if (a->cap == 0) {
		return NULL;
	}
	size_t mask = a->cap - 1;
	for (size_t i = key_hash(bus, path) & mask, n = 0; n < a->cap; i = (i + 1) & mask, n++) {
		struct vitrin_a11y_node *e = a->slots[i];
		if (e == NULL) {
			return NULL;
		}
		if (e != TOMB && strcmp(e->bus, bus) == 0 && strcmp(e->path, path) == 0) {
			return e;
		}
	}
	return NULL;
}

static bool rehash(struct vitrin_a11y *a, size_t cap) {
	struct vitrin_a11y_node **slots = calloc(cap, sizeof(*slots));
	if (slots == NULL) {
		return false;
	}
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *e = a->slots[i];
		if (e == NULL || e == TOMB) {
			continue;
		}
		size_t j = key_hash(e->bus, e->path) & (cap - 1);
		while (slots[j] != NULL) {
			j = (j + 1) & (cap - 1);
		}
		slots[j] = e;
	}
	free(a->slots);
	a->slots = slots;
	a->cap = cap;
	a->tombs = 0;
	return true;
}

static void free_refs(struct a11y_ref *refs, size_t n) {
	for (size_t i = 0; i < n; i++) {
		free(refs[i].bus);
		free(refs[i].path);
	}
	free(refs);
}

static void free_node(struct vitrin_a11y *a, struct vitrin_a11y_node *n) {
	if (n->settle && a->settling > 0) {
		a->settling--;
	}
	free(n->bus);
	free(n->path);
	free(n->name);
	free(n->desc);
	free(n->text);
	vitrin_text_runs_clear(&n->runs);
	free_refs(n->kids, n->n_kids);
	free_refs(n->was, n->n_was);
	free(n);
}

/* A new, empty node for (bus, path), or NULL when the cap is reached or
 * memory is out. Its fields are filled by reads (part 2). */
static struct vitrin_a11y_node *insert(struct vitrin_a11y *a, const char *bus, const char *path) {
	if (a->len >= VITRIN_A11Y_MAX_NODES) {
		a->refused = true;
		if (!a->cap_logged) {
			wlr_log(WLR_ERROR,
				"a11y: the app's tree passed %d nodes; the mirror stops growing there",
				VITRIN_A11Y_MAX_NODES);
			a->cap_logged = true;
		}
		return NULL;
	}
	if ((a->len + a->tombs + 1) * 4 >= a->cap * 3) {
		size_t cap = a->cap == 0 ? 64 : (a->len + 1) * 4 >= a->cap * 2 ? a->cap * 2 : a->cap;
		if (!rehash(a, cap)) {
			return NULL;
		}
	}
	struct vitrin_a11y_node *n = calloc(1, sizeof(*n));
	if (n == NULL || (n->bus = strdup(bus)) == NULL || (n->path = strdup(path)) == NULL) {
		if (n != NULL) {
			free(n->bus);
			free(n);
		}
		return NULL;
	}
	size_t mask = a->cap - 1;
	size_t i = key_hash(bus, path) & mask;
	while (a->slots[i] != NULL && a->slots[i] != TOMB) {
		i = (i + 1) & mask;
	}
	if (a->slots[i] == TOMB) {
		a->tombs--;
	}
	a->slots[i] = n;
	a->len++;
	return n;
}

static void mark_from(struct vitrin_a11y *a, struct vitrin_a11y_node *n, int depth) {
	if (n == NULL || n->mark || depth > A11Y_MAX_DEPTH) {
		return;
	}
	n->mark = true;
	for (size_t i = 0; i < n->n_kids; i++) {
		mark_from(a, lookup(a, n->kids[i].bus, n->kids[i].path), depth + 1);
	}
	for (size_t i = 0; i < n->n_was; i++) {
		mark_from(a, lookup(a, n->was[i].bus, n->was[i].path), depth + 1);
	}
}

/* Drop every node no embedded root reaches. Run after anything that can
 * detach a subtree: a children-changed removal, a refetched child list, a
 * root leaving. A read still in flight for a dropped node finds no node
 * when it is answered, and is discarded. */
static void sweep(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	for (size_t i = 0; i < a->cap; i++) {
		if (a->slots[i] != NULL && a->slots[i] != TOMB) {
			a->slots[i]->mark = false;
		}
	}
	const struct vitrin_a11y_bus *b = &s->a11y_bus;
	for (size_t i = 0; i < b->n_plugs; i++) {
		mark_from(a, lookup(a, b->plugs[i].bus_name, b->plugs[i].path), 0);
	}
	size_t dropped = 0;
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *n = a->slots[i];
		if (n != NULL && n != TOMB && !n->mark) {
			a->slots[i] = TOMB;
			a->tombs++;
			a->len--;
			free_node(a, n);
			dropped++;
		}
	}
	if (dropped > 0) {
		a->gen++;
		a->dirty = true;
		a->parts_due = true; /* there is room for more now */
	}
}

/* ---- part 2: reads -------------------------------------------------------- */

enum read_kind {
	R_ROLE, R_STATES, R_NAME, R_DESC, R_IFACES, R_TEXT, R_KIDS, R_PARENT, R_EXTENTS,
	R_ATTRS, R_NROWS, R_COUNT, R_ROW,
	R_FOCUS, /* the states again (a11y.h, FOCUS LEFT WITHOUT A WORD); quiet */
};

static const char *const read_names[] = {
	"GetRole", "GetState", "Name", "Description", "GetInterfaces", "GetText", "GetChildren",
	"Parent", "GetExtents", "GetAttributes", "NRows", "ChildCount", "GetChildAtIndex",
	"GetState",
};

struct a11y_read {
	struct vitrin_shim *s;
	enum read_kind kind;
	unsigned retries; /* times the daemon has refused it (LimitsExceeded) */
	unsigned steps;   /* R_PARENT: how far up the climb has come; R_ROW: the index */
	/* A re-read for SILENT REMOVALS (a11y.h): not counted in `pending`,
	 * because the mirror it corrects is already whole and may be pushed
	 * while it is on its way. The reads its reply starts (a newly listed
	 * child's fields) are counted, as at any walk. */
	bool quiet;
	/* A relayout sweep's re-read (a11y.h, MOVED WITHOUT A WORD): quiet, and
	 * counted in `sweeping` from its enqueue to its free, so one sweep is on
	 * the bus at a time. */
	bool sweep;
	char *bus;
	char *path;
	struct a11y_read *next; /* the queue, while it waits */
};

static void sweep_ended(struct vitrin_shim *s);

/* Every read ends here: answered, dropped unsent, refused, or taken by a
 * closing connection. */
static void read_call_free(void *userdata) {
	struct a11y_read *c = userdata;
	if (c->sweep && c->s->a11y.sweeping > 0 && --c->s->a11y.sweeping == 0) {
		sweep_ended(c->s);
	}
	if (c->kind == R_FOCUS && c->s->a11y.refocusing > 0) {
		c->s->a11y.refocusing--;
	}
	free(c->bus);
	free(c->path);
	free(c);
}

static int on_read_reply(sd_bus_message *m, void *userdata, sd_bus_error *ret_error);

/* Put one queued read on the bus. The slot floats on the bus, so a
 * connection that closes takes every outstanding read with it, and the
 * destroy callback frees what each carried. */
static void send_read(struct vitrin_shim *s, struct a11y_read *c) {
	struct vitrin_a11y *a = &s->a11y;
	sd_bus *conn = s->a11y_bus.bus;
	sd_bus_message *m = NULL;
	const char *bus = c->bus, *path = c->path;
	int r;
	switch (c->kind) {
	case R_ROLE:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_ACCESSIBLE, "GetRole");
		break;
	case R_STATES:
	case R_FOCUS:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_ACCESSIBLE, "GetState");
		break;
	case R_IFACES:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_ACCESSIBLE,
			"GetInterfaces");
		break;
	case R_KIDS:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_ACCESSIBLE,
			"GetChildren");
		break;
	case R_ATTRS:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_ACCESSIBLE,
			"GetAttributes");
		break;
	case R_ROW:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_ACCESSIBLE,
			"GetChildAtIndex");
		if (r >= 0) {
			r = sd_bus_message_append(m, "i", (int32_t)c->steps);
		}
		break;
	case R_NAME:
	case R_DESC:
	case R_PARENT:
	case R_COUNT:
	case R_NROWS:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, DBUS_IFACE_PROPERTIES, "Get");
		if (r >= 0) {
			r = sd_bus_message_append(m, "ss",
				c->kind == R_NROWS ? ATSPI_IFACE_TABLE : ATSPI_IFACE_ACCESSIBLE,
				read_names[c->kind]);
		}
		break;
	case R_TEXT:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_TEXT, "GetText");
		if (r >= 0) {
			r = sd_bus_message_append(m, "ii", 0, -1);
		}
		break;
	case R_EXTENTS:
		r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_COMPONENT,
			"GetExtents");
		if (r >= 0) {
			r = sd_bus_message_append(m, "u", ATSPI_COORD_TYPE_WINDOW);
		}
		break;
	default:
		r = -EINVAL;
	}
	sd_bus_slot *slot = NULL;
	if (r >= 0) {
		r = sd_bus_call_async(conn, &slot, m, on_read_reply, c, 0);
	}
	sd_bus_message_unref(m);
	if (r < 0) {
		a->errors++;
		if (!c->quiet && a->pending > 0) {
			a->pending--;
		}
		if (c->kind == R_PARENT && a->climbs > 0) {
			a->climbs--;
		}
		struct vitrin_a11y_node *n = c->kind == R_ROW ? lookup(a, bus, path) : NULL;
		if (n != NULL && n->asked > 0) {
			n->asked--;
		}
		wlr_log(WLR_ERROR, "a11y: could not ask %s %s for its state (%s)", bus, path,
			strerror(-r));
		read_call_free(c);
		return;
	}
	sd_bus_slot_set_destroy_callback(slot, read_call_free);
	sd_bus_slot_set_floating(slot, 1);
	sd_bus_slot_unref(slot);
	a->inflight++;
}

/* Move queued reads onto the bus while fewer than VITRIN_A11Y_MAX_INFLIGHT
 * are there (a11y.h says why there is a bound). A read whose node was swept
 * while it waited is dropped unsent -- except a climb's, whose node is by
 * definition one the mirror does not hold. The rows of a very large list go
 * first: only a few are asked for at a time, and each few would otherwise wait
 * for all that was queued since the last, a whole relayout sweep among it. */
static void pump(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (s->a11y_bus.bus == NULL) {
		return; /* the queue is freed by vitrin_a11y_finish */
	}
	while (a->inflight < VITRIN_A11Y_MAX_INFLIGHT &&
			(a->row_queue.head != NULL || a->queue.head != NULL)) {
		struct a11y_queue *q = a->row_queue.head != NULL ? &a->row_queue : &a->queue;
		struct a11y_read *c = q->head;
		q->head = c->next;
		if (q->head == NULL) {
			q->tail = NULL;
		}
		c->next = NULL;
		if (c->kind != R_PARENT && lookup(a, c->bus, c->path) == NULL) {
			if (!c->quiet && a->pending > 0) {
				a->pending--;
			}
			read_call_free(c);
			continue;
		}
		send_read(s, c);
	}
}

/* Queue one async read. `pending` counts it from here, so a push still
 * waits for every read the walk has asked for, queued or on the bus. */
static void enqueue_read(struct vitrin_shim *s, const char *bus, const char *path,
		enum read_kind kind, unsigned retries, unsigned steps, bool quiet, bool sweep) {
	struct vitrin_a11y *a = &s->a11y;
	if (s->a11y_bus.bus == NULL) {
		return;
	}
	struct a11y_read *c = calloc(1, sizeof(*c));
	if (c == NULL || (c->bus = strdup(bus)) == NULL || (c->path = strdup(path)) == NULL) {
		if (c != NULL) {
			read_call_free(c);
		}
		a->errors++;
		if (kind == R_PARENT && a->climbs > 0) {
			a->climbs--;
		}
		wlr_log(WLR_ERROR, "a11y: could not ask %s %s for its state (%s)", bus, path,
			strerror(ENOMEM));
		return;
	}
	c->s = s;
	c->kind = kind;
	c->retries = retries;
	c->steps = steps;
	c->quiet = quiet || sweep;
	c->sweep = sweep;
	if (sweep) {
		a->sweeping++;
	}
	if (kind == R_FOCUS) {
		a->refocusing++;
	}
	struct a11y_queue *q = kind == R_ROW ? &a->row_queue : &a->queue;
	if (q->tail != NULL) {
		q->tail->next = c;
	} else {
		q->head = c;
	}
	q->tail = c;
	if (!c->quiet) {
		a->pending++;
	}
	pump(s);
}

static void enqueue(struct vitrin_shim *s, const char *bus, const char *path, enum read_kind kind,
		unsigned retries, unsigned steps, bool quiet) {
	enqueue_read(s, bus, path, kind, retries, steps, quiet, false);
}

static void issue(struct vitrin_shim *s, const char *bus, const char *path, enum read_kind kind) {
	enqueue(s, bus, path, kind, 0, 0, false);
}

/* A quiet read (struct a11y_read). */
static void reread(struct vitrin_shim *s, struct vitrin_a11y_node *n, enum read_kind kind) {
	s->a11y.rechecks++;
	enqueue(s, n->bus, n->path, kind, 0, 0, true);
}

/* Read every field of one node. The role goes first: its reply asks for the
 * child list (set_role), whose own reply walks on. */
static void fetch_node(struct vitrin_shim *s, struct vitrin_a11y_node *n) {
	issue(s, n->bus, n->path, R_ROLE);
	issue(s, n->bus, n->path, R_STATES);
	issue(s, n->bus, n->path, R_NAME);
	issue(s, n->bus, n->path, R_DESC);
	issue(s, n->bus, n->path, R_IFACES);
}

/* What to ask a node for its children with: a list for how many there are
 * (a11y.h, A VERY LARGE LIST), any other node for all of them. */
static enum read_kind kids_read(const struct vitrin_a11y_node *n) {
	return vitrin_a11y_is_list(n->role) ? R_COUNT : R_KIDS;
}

/* Ask a list, or a row of one, what it says of how many rows there are (a11y.h,
 * HOW MANY ROWS), and an alert which of two things it is (a11y_norm.c, FIREFOX'S
 * ALERT). */
static void ask_attrs(struct vitrin_shim *s, const struct vitrin_a11y_node *n, bool sweep) {
	bool list = vitrin_a11y_is_list(n->role);
	if (list || vitrin_a11y_is_row(n->role) || vitrin_a11y_is_alert(n->role)) {
		enqueue_read(s, n->bus, n->path, R_ATTRS, 0, 0, sweep, sweep);
	}
	if (list && n->table) {
		enqueue_read(s, n->bus, n->path, R_NROWS, 0, 0, sweep, sweep);
	}
}

static bool said_count(const struct vitrin_a11y_node *n) {
	return n->pos_in_set > 0 || n->set_size > 0 || n->item_count > 0;
}

/* The rows among `n`'s own children, those not read yet included. */
static size_t count_rows(struct vitrin_a11y *a, const struct vitrin_a11y_node *n) {
	size_t rows = n->unread;
	for (size_t i = 0; i < n->n_kids; i++) {
		struct vitrin_a11y_node *k = lookup(a, n->kids[i].bus, n->kids[i].path);
		rows += k != NULL && vitrin_a11y_is_row(k->role);
	}
	return rows;
}

/* ... and ask again what may have changed with the frame just drawn. Of a web
 * page's list, one row for them all, and the others only while something says
 * that there are more rows than it has drawn: else they say the browser's own
 * count, which is never passed on, and a page that has drawn all of its rows can
 * have thousands. A node is asked once in a sweep, however often it is listed. */
static void sweep_counts(struct vitrin_shim *s, const struct vitrin_a11y_node *n) {
	struct vitrin_a11y *a = &s->a11y;
	if (vitrin_a11y_is_list(n->role) && (n->table || said_count(n))) {
		ask_attrs(s, n, true);
	}
	size_t rows = count_rows(a, n);
	bool more = n->item_count > rows, asked = false;
	for (size_t i = 0; i < n->n_kids && !more; i++) {
		struct vitrin_a11y_node *k = lookup(a, n->kids[i].bus, n->kids[i].path);
		more = k != NULL && vitrin_a11y_is_row(k->role) && k->set_size > rows;
	}
	for (size_t i = 0; i < n->n_kids; i++) {
		struct vitrin_a11y_node *k = lookup(a, n->kids[i].bus, n->kids[i].path);
		if (k == NULL || !vitrin_a11y_is_row(k->role) || k->counts_swept == a->relayouts) {
			continue;
		}
		if (k->markup ? more || !asked : said_count(k)) {
			k->counts_swept = a->relayouts;
			ask_attrs(s, k, true);
			asked = true;
		}
	}
}

/* `n` had `before` rows and may have fewer now. In a web page a count that was
 * not over them may be the browser's own, which nothing says has changed with
 * them: it must not be left standing over the rows that remain, where it would
 * read as a page's word that some are missing. */
static void rows_left(struct vitrin_a11y *a, struct vitrin_a11y_node *n, size_t before) {
	size_t now = count_rows(a, n);
	if (now >= before) {
		return;
	}
	if (n->markup && n->item_count <= before && n->item_count > now) {
		n->item_count = (uint32_t)now;
	}
	for (size_t i = 0; i < n->n_kids; i++) {
		struct vitrin_a11y_node *k = lookup(a, n->kids[i].bus, n->kids[i].path);
		if (k != NULL && k->markup && k->set_size <= before && k->set_size > now) {
			k->set_size = (uint32_t)now;
		}
	}
}

/* The role, from a read or a signal, and the reads that depend on it. */
static void set_role(struct vitrin_shim *s, struct vitrin_a11y_node *n, uint32_t role) {
	bool changed = !(n->have & HAVE_ROLE) || n->role != role;
	n->role = role;
	n->have |= HAVE_ROLE;
	s->a11y.gen += changed;
	if (changed || n->refreshing) {
		ask_attrs(s, n, false);
	}
	if (!(n->have & HAVE_KIDS) || n->refreshing) {
		issue(s, n->bus, n->path, kids_read(n));
	}
}

static void refetch(struct vitrin_shim *s, struct vitrin_a11y_node *n, enum read_kind kind) {
	s->a11y.refetches++;
	issue(s, n->bus, n->path, kind);
}

/* `n`'s children changed, and with them its text, if it has one (a11y.h, TEXT
 * IN THE CHILDREN). None while one is on its way, as in recheck. */
static void retext(struct vitrin_shim *s, struct vitrin_a11y_node *n) {
	if (n->retexting || !n->text_iface || !(n->have & HAVE_TEXT)) {
		return;
	}
	n->retexting = true;
	refetch(s, n, R_TEXT);
}

/* Whether any of a rectangle is on the shim's output, which no surface of the
 * app's is seen past. */
static bool on_output(const struct vitrin_shim *s, const int32_t e[4]) {
	return e[2] > 0 && e[3] > 0 && e[0] < (int64_t)s->cfg.width &&
	       e[1] < (int64_t)s->cfg.height && (int64_t)e[0] + e[2] > 0 &&
	       (int64_t)e[1] + e[3] > 0;
}

/* Ask a node that moved for its states (a11y.h, STATES OF WHAT MOVED). */
static void ask_moved(struct vitrin_shim *s, const struct vitrin_a11y_node *n, bool sweep) {
	s->a11y.restates++;
	enqueue_read(s, n->bus, n->path, R_STATES, 0, 0, true, sweep);
}

/* The focus came to a node since the last call: if the mirror holds more than
 * one focused, ask each whether it still is (a11y.h, FOCUS LEFT WITHOUT A
 * WORD). Not while the last such reads are out, so an app has one of them a
 * node to answer, however often it says that the focus came. */
static void ask_focused(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (!a->focus_came || a->refocusing > 0) {
		return;
	}
	a->focus_came = false;
	size_t held = 0;
	for (int ask = 0; ask < 2 && (ask == 0 || held > 1); ask++) {
		for (size_t i = 0; i < a->cap; i++) {
			struct vitrin_a11y_node *e = a->slots[i];
			if (e == NULL || e == TOMB || (e->states[0] & 1u << STATE_FOCUSED) == 0) {
				continue;
			}
			if (ask) {
				reread(s, e, R_FOCUS);
			} else {
				held++;
			}
		}
	}
}

/* Re-read one node's child list, because the app may have dropped a child
 * without saying so (a11y.h, SILENT REMOVALS). Quiet, so it never holds a
 * push back. None while one is already on its way: by the ordering
 * argument in a11y.h, a read the app has not answered yet is answered after
 * the signal that asks for this one, so it already carries the change. */
static void recheck(struct vitrin_shim *s, struct vitrin_a11y_node *n) {
	if (n->rechecking || n->refreshing || !(n->have & HAVE_KIDS)) {
		return;
	}
	n->rechecking = true;
	reread(s, n, kids_read(n));
}

/* Bounded strdup: at most VITRIN_A11Y_MAX_STRING bytes, cut back to the
 * start of a UTF-8 sequence so a cut never splits a character. */
static char *dup_bounded(struct vitrin_a11y *a, const char *v) {
	size_t len = strlen(v);
	if (len > VITRIN_A11Y_MAX_STRING) {
		len = VITRIN_A11Y_MAX_STRING;
		while (len > 0 && ((unsigned char)v[len] & 0xC0) == 0x80) {
			len--;
		}
		if (!a->trunc_logged) {
			wlr_log(WLR_ERROR, "a11y: a string from the app was cut at %u bytes",
				VITRIN_A11Y_MAX_STRING);
			a->trunc_logged = true;
		}
	}
	return strndup(v, len);
}

static bool set_string(struct vitrin_a11y *a, char **field, const char *v) {
	if (*field != NULL && strcmp(*field, v) == 0) {
		return false;
	}
	char *copy = dup_bounded(a, v);
	if (copy == NULL) {
		return false;
	}
	free(*field);
	*field = copy;
	return true;
}

static bool ref_equal(const struct a11y_ref *ref, const char *bus, const char *path);

static bool is_null_ref(const char *path) {
	return strcmp(path, ATSPI_NULL_PATH) == 0;
}

/* A child named in a list the mirror just accepted: walk it if it is new. */
static void adopt(struct vitrin_shim *s, const char *bus, const char *path) {
	struct vitrin_a11y *a = &s->a11y;
	if (lookup(a, bus, path) != NULL) {
		return;
	}
	struct vitrin_a11y_node *n = insert(a, bus, path);
	if (n != NULL) {
		fetch_node(s, n);
		n->settle = true;
		a->settling++;
		n->late = true;
	}
}

/* The answer to GetChildren: the node's child list, replaced whole. Used by
 * the walk and by a refetch alike; what the new list no longer names is
 * swept, what it newly names is walked. */
static int read_kids(struct vitrin_shim *s, struct vitrin_a11y_node *n, sd_bus_message *m) {
	struct a11y_ref *kids = NULL;
	size_t len = 0, cap = 0;
	int r = sd_bus_message_enter_container(m, 'a', "(so)");
	while (r >= 0) {
		const char *bus = NULL, *path = NULL;
		r = sd_bus_message_read(m, "(so)", &bus, &path);
		if (r <= 0) {
			break;
		}
		if (is_null_ref(path)) {
			continue;
		}
		if (len == cap) {
			cap = cap == 0 ? 8 : cap * 2;
			struct a11y_ref *grown = realloc(kids, cap * sizeof(*kids));
			if (grown == NULL) {
				r = -ENOMEM;
				break;
			}
			kids = grown;
		}
		kids[len].bus = strdup(bus);
		kids[len].path = strdup(path);
		len++;
		if (kids[len - 1].bus == NULL || kids[len - 1].path == NULL) {
			r = -ENOMEM;
			break;
		}
	}
	if (r < 0) {
		free_refs(kids, len);
		return r;
	}
	bool same = (n->have & HAVE_KIDS) && n->n_kids == len && n->was == NULL;
	size_t rows = count_rows(&s->a11y, n);
	n->unread = 0;
	n->distrust = false;
	free_refs(n->was, n->n_was);
	n->was = NULL;
	n->n_was = 0;
	for (size_t i = 0; same && i < len; i++) {
		same = strcmp(n->kids[i].bus, kids[i].bus) == 0 &&
		       strcmp(n->kids[i].path, kids[i].path) == 0;
	}
	if (same) {
		free_refs(kids, len);
		return 0;
	}
	/* A child the mirror held that the app no longer lists left with no
	 * removal announced: an announced one would have patched the list
	 * already (a11y.h, SILENT REMOVALS). */
	size_t dropped = 0;
	if (n->have & HAVE_KIDS) {
		for (size_t i = 0; i < n->n_kids; i++) {
			bool kept = false;
			for (size_t j = 0; j < len && !kept; j++) {
				kept = ref_equal(&kids[j], n->kids[i].bus, n->kids[i].path);
			}
			dropped += !kept;
		}
	}
	free_refs(n->kids, n->n_kids);
	n->kids = kids;
	n->n_kids = len;
	n->have |= HAVE_KIDS;
	rows_left(&s->a11y, n, rows);
	s->a11y.gen++;
	s->a11y.dirty = true;
	/* `n` stays valid through adopt (insert never frees a node) but not
	 * through sweep, so copy the list's refs before walking them. */
	for (size_t i = 0; i < len; i++) {
		struct vitrin_a11y_node *k = lookup(&s->a11y, kids[i].bus, kids[i].path);
		if (k == NULL) {
			adopt(s, kids[i].bus, kids[i].path);
		} else if (dropped > 0) {
			/* The change that dropped a child without a word is the kind
			 * that changes its siblings without a word too: re-read, once,
			 * what the mirror shows of each (its states, name and
			 * description), and its child list where it has one. */
			reread(s, k, R_STATES);
			reread(s, k, R_NAME);
			reread(s, k, R_DESC);
			if (k->n_kids > 0) {
				recheck(s, k);
			}
		}
	}
	if (dropped > 0) {
		s->a11y.silent_drops += dropped;
		wlr_log(WLR_DEBUG, "a11y: %s %s no longer lists %zu child(ren) it never "
				   "announced removing", n->bus, n->path, dropped);
	}
	sweep(s);
	return 0;
}

/* ---- a very large list (a11y.h) ---- */

/* Whether the mirror has room for more of `n`'s children than it holds. It has
 * for a list it reads again: the nodes of the one before are there. */
static bool can_read_on(const struct vitrin_a11y *a, const struct vitrin_a11y_node *n) {
	return n->unread > 0 && n->n_kids < VITRIN_A11Y_MAX_NODES &&
	       (a->len < VITRIN_A11Y_MAX_NODES || n->was != NULL);
}

/* Keep VITRIN_A11Y_ROWS_ASKED calls out until the part being read is in. Last
 * in its caller: the sweep at the end may free nodes. */
static void read_on(struct vitrin_shim *s, struct vitrin_a11y_node *n) {
	struct vitrin_a11y *a = &s->a11y;
	if (n->asked == 0) {
		n->next = n->n_kids; /* answers that did not fit are asked for again */
	}
	size_t end = n->n_kids + n->unread;
	end = n->goal < end ? n->goal : end;
	while (can_read_on(a, n) && n->asked < VITRIN_A11Y_ROWS_ASKED && n->next < end) {
		n->asked++;
		enqueue(s, n->bus, n->path, R_ROW, 0, (unsigned)n->next++, false);
	}
	if (n->asked > 0) {
		return;
	}
	a->parts_due |= n->distrust || can_read_on(a, n);
	if (n->was != NULL) {
		free_refs(n->was, n->n_was);
		n->was = NULL;
		n->n_was = 0;
		sweep(s);
	}
}

/* The answer to ChildCount. A list that is not very large is read in one call,
 * as any other node's children are. */
static void count_reply(struct vitrin_shim *s, struct vitrin_a11y_node *n, uint32_t count,
		bool quiet) {
	struct vitrin_a11y *a = &s->a11y;
	if (count <= VITRIN_A11Y_PART) {
		n->rechecking |= quiet;
		enqueue(s, n->bus, n->path, R_KIDS, 0, 0, quiet);
		return;
	}
	n->refreshing = false;
	n->distrust |= !(n->have & HAVE_KIDS) || n->n_kids + n->unread != count;
	if (!n->distrust) {
		return; /* every change since it was read was announced, and applied */
	}
	if (n->asked > 0) {
		return; /* being read: read_parts reads it again once that part is in, so
			 * that an app whose count never holds still does not hold every push */
	}
	/* From the start, and as far as it had been read before the next push, so
	 * that a list read again is never pushed shorter than it was. */
	n->goal = n->n_kids > VITRIN_A11Y_PART ? n->n_kids : VITRIN_A11Y_PART;
	if (n->was == NULL) {
		n->was = n->kids;
		n->n_was = n->n_kids;
	} else {
		free_refs(n->kids, n->n_kids);
	}
	n->kids = NULL;
	n->n_kids = 0;
	n->unread = count;
	n->distrust = false;
	n->have |= HAVE_KIDS;
	a->gen++;
	a->dirty = true;
	read_on(s, n);
}

/* The answer to GetChildAtIndex(i): the row after the ones the mirror holds, or
 * nothing it can use. The app sends its signals and answers in one order, so by
 * the time this one is here, `kids` has every change the app made before it, and
 * an answer for the index `kids` ends at is the next row whatever has moved
 * since the question. */
static void row_reply(struct vitrin_shim *s, struct vitrin_a11y_node *n, size_t i, const char *bus,
		const char *path) {
	if (n->asked > 0) {
		n->asked--;
	}
	if (i == n->n_kids && n->unread > 0) {
		struct a11y_ref *grown = realloc(n->kids, (n->n_kids + 1) * sizeof(*grown));
		struct a11y_ref ref = {strdup(bus), strdup(path)};
		n->kids = grown != NULL ? grown : n->kids;
		if (grown == NULL || ref.bus == NULL || ref.path == NULL) {
			free(ref.bus);
			free(ref.path);
			n->goal = n->n_kids; /* out of memory: the rest stays unread */
		} else {
			n->kids[n->n_kids++] = ref;
			n->unread--;
			s->a11y.gen++;
			s->a11y.dirty = true;
			/* A child the app would not name keeps its place in the list. It
			 * has no node, so it counts as one left out. */
			if (!is_null_ref(path)) {
				adopt(s, bus, path);
			}
		}
	}
	read_on(s, n);
}

/* Give a node to every child the mirror had no room for, while there is some.
 * The way down is mark_from's, and so are the nodes it passes over: one below the
 * depth bound would only be swept again. */
static void adopt_refused(struct vitrin_shim *s, struct vitrin_a11y_node *n, int depth) {
	struct vitrin_a11y *a = &s->a11y;
	if (n == NULL || n->mark || depth >= A11Y_MAX_DEPTH) {
		return;
	}
	n->mark = true;
	for (size_t i = 0; i < n->n_kids; i++) {
		const struct a11y_ref *k = &n->kids[i];
		struct vitrin_a11y_node *kid = lookup(a, k->bus, k->path);
		if (kid != NULL) {
			adopt_refused(s, kid, depth + 1);
		} else if (!is_null_ref(k->path)) {
			adopt(s, k->bus, k->path);
		}
		if (a->refused) {
			return;
		}
	}
}

/* What has been read of the very large lists has gone up: read the next part
 * of each, or, of one that changed under the reading, its length again. */
static void read_parts(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (!a->parts_due) {
		return;
	}
	a->parts_due = false;
	if (a->refused && a->len < VITRIN_A11Y_MAX_NODES) {
		a->refused = false;
		for (size_t i = 0; i < a->cap; i++) {
			if (a->slots[i] != NULL && a->slots[i] != TOMB) {
				a->slots[i]->mark = false;
			}
		}
		const struct vitrin_a11y_bus *b = &s->a11y_bus;
		for (size_t i = 0; i < b->n_plugs && !a->refused; i++) {
			adopt_refused(s, lookup(a, b->plugs[i].bus_name, b->plugs[i].path), 0);
		}
	}
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *n = a->slots[i];
		if (n == NULL || n == TOMB || n->asked > 0) {
			continue;
		}
		if (n->distrust && n->n_kids + n->unread > VITRIN_A11Y_PART) {
			recheck(s, n);
		} else if (can_read_on(a, n)) {
			n->goal = n->n_kids + VITRIN_A11Y_PART;
			read_on(s, n);
		}
	}
}

/* ---- the late re-read (a11y.h, LATE RE-READ) ---- */

static uint64_t now_ms(void) {
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000u + (uint64_t)ts.tv_nsec / 1000000u;
}

/* A node that owes the late re-read starts its clock once its states and
 * its extents (or the absence of Component) have been read the first time:
 * the late re-read is VITRIN_A11Y_LATE_MS after the app's first answer, so
 * it is never spent before the app was even asked. */
static void late_arm(struct vitrin_shim *s, struct vitrin_a11y_node *n) {
	struct vitrin_a11y *a = &s->a11y;
	unsigned need = HAVE_STATES | HAVE_IFACES | HAVE_EXTENTS;
	if (!n->late || n->late_at != 0 || (n->have & need) != need) {
		return;
	}
	n->late_at = now_ms() + VITRIN_A11Y_LATE_MS;
	if (!a->late_armed && a->late_timer != NULL) {
		wl_event_source_timer_update(a->late_timer, VITRIN_A11Y_LATE_MS);
		a->late_armed = true;
	}
}

static int on_late_timer(void *data) {
	struct vitrin_shim *s = data;
	struct vitrin_a11y *a = &s->a11y;
	a->late_armed = false;
	uint64_t now = now_ms(), next = UINT64_MAX;
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *n = a->slots[i];
		if (n == NULL || n == TOMB || !n->late || n->late_at == 0) {
			continue;
		}
		if (n->late_at > now) {
			next = n->late_at < next ? n->late_at : next;
			continue;
		}
		n->late = false;
		a->lates++;
		issue(s, n->bus, n->path, R_STATES);
		if (n->component) {
			issue(s, n->bus, n->path, R_EXTENTS);
		}
		if (n->text_iface) {
			issue(s, n->bus, n->path, R_TEXT);
		}
		ask_attrs(s, n, false);
	}
	if (next != UINT64_MAX && a->late_timer != NULL) {
		uint64_t wait = next - now;
		wait = wait > VITRIN_A11Y_LATE_BATCH_MS ? wait : VITRIN_A11Y_LATE_BATCH_MS;
		wl_event_source_timer_update(a->late_timer, (int)wait);
		a->late_armed = true;
	}
	vitrin_a11y_bus_pump(s);
	return 0;
}

/* ---- the relayout sweep (a11y.h, MOVED WITHOUT A WORD) ---- */

/* The shim composed new pixels from the app: (re)start the sweep's clock, so it runs
 * VITRIN_A11Y_RELAYOUT_MS after the app's last frame, and never more than
 * VITRIN_A11Y_RELAYOUT_MAX_MS after the first frame it waits for. */
static void relayout_arm(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (a->relayout_timer == NULL || a->len == 0) {
		return;
	}
	uint64_t now = now_ms();
	if (a->relayout_first == 0) {
		a->relayout_first = now;
	}
	uint64_t due = now + VITRIN_A11Y_RELAYOUT_MS;
	uint64_t cap = a->relayout_first + VITRIN_A11Y_RELAYOUT_MAX_MS;
	if (due > cap) {
		due = cap;
	}
	/* A node in transition is re-read on its own clock (IN TRANSITION),
	 * which the app's frames never push back. */
	if (a->settle_at != 0 && due > a->settle_at) {
		due = a->settle_at;
	}
	/* 0 would disarm the timer: a sweep already due runs on the next turn. */
	wl_event_source_timer_update(a->relayout_timer, due > now ? (int)(due - now) : 1);
}

static int on_relayout_timer(void *data) {
	struct vitrin_shim *s = data;
	struct vitrin_a11y *a = &s->a11y;
	if (a->sweeping > 0) {
		/* The app drew again while the last sweep was on the bus; some of
		 * its answers may predate that frame. One more, once it ends. */
		a->relayout_again = true;
		return 0;
	}
	a->relayout_first = 0;
	a->settle_at = 0;
	a->swept_at = now_ms();
	a->sweep_clean = true;
	/* IN TRANSITION: only a sweep the app could have moved before counts. */
	a->sweep_counts = a->freed || !vitrin_upstream_app_held(s);
	a->freed = false;
	a->relayouts++;
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *n = a->slots[i];
		if (n != NULL && n != TOMB && (n->have & HAVE_EXTENTS) && n->component) {
			enqueue_read(s, n->bus, n->path, R_EXTENTS, 0, 0, true, true);
		}
		if (n != NULL && n != TOMB) {
			sweep_counts(s, n);
		}
	}
	vitrin_a11y_bus_pump(s);
	return 0;
}

static void sweep_ended(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (a->relayout_timer == NULL) {
		return;
	}
	if (a->relayout_again) {
		a->relayout_again = false;
		wl_event_source_timer_update(a->relayout_timer, 1);
		return;
	}
	/* IN TRANSITION: a node still marked owes the sweep that settles it,
	 * VITRIN_A11Y_RELAYOUT_MS from now whether or not the app draws again;
	 * its frames cannot push it back (relayout_arm). */
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *n = a->slots[i];
		if (n != NULL && n != TOMB && n->moving) {
			uint64_t now = now_ms();
			if (a->relayout_first == 0) {
				a->relayout_first = now;
			}
			a->settle_at = now + VITRIN_A11Y_RELAYOUT_MS;
			wl_event_source_timer_update(a->relayout_timer, VITRIN_A11Y_RELAYOUT_MS);
			return;
		}
	}
	/* DESCRIBED: nothing is moving. If this sweep began long enough after the
	 * app was free to draw and found nothing, the tree describes the last
	 * frame; the round's end says so. If not, one more, unless something has
	 * started its clock: once the app has been free that long, or, while it is
	 * still held, after another VITRIN_A11Y_RELAYOUT_MS. */
	if (a->sweep_clean && a->free_at != 0 &&
			a->swept_at >= a->free_at + VITRIN_A11Y_RELAYOUT_MS) {
		a->described = true;
	} else if (!a->described && a->relayout_first == 0) {
		uint64_t now = now_ms();
		uint64_t due = (a->free_at != 0 ? a->free_at : now) + VITRIN_A11Y_RELAYOUT_MS;
		a->relayout_first = now;
		wl_event_source_timer_update(a->relayout_timer, due > now ? (int)(due - now) : 1);
	}
}

/* DESCRIBED: something was drawn or found moved. The sweep under way proves
 * nothing, and what the app may still have to draw is counted from the next
 * moment it is free to. */
static void unsettle(struct vitrin_a11y *a) {
	a->sweep_clean = false;
	a->free_at = 0;
}

/* DESCRIBED: if the shim holds no frame callback of the app's, it is free to
 * draw now. If it holds one, vitrin_a11y_frame_relayed says when. */
static void note_free(struct vitrin_shim *s) {
	if (s->a11y.free_at == 0 && !vitrin_upstream_app_held(s)) {
		s->a11y.free_at = now_ms();
	}
}

/* DESCRIBED: the last pushed tree may not fit the last frame any more. */
static void undescribe(struct vitrin_shim *s) {
	s->a11y.described = false;
	s->a11y.described_said = false;
	unsettle(&s->a11y);
	vitrin_upstream_set_described(s, false);
}

/* An attribute that is a count: 0 when it is not one, such as the "-1" with
 * which a page says that it does not know. */
static uint32_t parse_count(const char *v) {
	uint32_t n = 0;
	for (const char *p = v; *p != '\0'; p++) {
		if (*p < '0' || *p > '9' || n > (INT32_MAX - 9) / 10) {
			return 0;
		}
		n = n * 10 + (uint32_t)(*p - '0');
	}
	return n;
}

static void apply_reply(struct vitrin_shim *s, struct a11y_read *c, sd_bus_message *m) {
	struct vitrin_a11y *a = &s->a11y;
	struct vitrin_a11y_node *n = lookup(a, c->bus, c->path);
	if (n == NULL) {
		return; /* swept while the read was in flight */
	}
	if ((c->kind == R_KIDS || c->kind == R_COUNT) && c->quiet) {
		n->rechecking = false; /* count_reply may set it again */
	} else if (c->kind == R_KIDS) {
		n->refreshing = false;
	} else if (c->kind == R_TEXT) {
		n->retexting = false;
	}
	if (sd_bus_message_is_method_error(m, NULL)) {
		const sd_bus_error *e = sd_bus_message_get_error(m);
		const char *ename = e != NULL && e->name != NULL ? e->name : "?";
		/* The daemon's refusal, not the app's answer: ask again. */
		if (strcmp(ename, "org.freedesktop.DBus.Error.LimitsExceeded") == 0 &&
				c->retries < VITRIN_A11Y_MAX_RETRIES) {
			if (a->retries++ == 0) {
				wlr_log(WLR_INFO, "a11y: the bus refused a read past its reply limit; "
						  "re-queued (logged once)");
			}
			enqueue_read(s, c->bus, c->path, c->kind, c->retries + 1, c->steps, c->quiet,
				c->sweep);
			return;
		}
		a->errors++;
		if (c->quiet) {
			return; /* what the mirror holds stays */
		}
		wlr_log(WLR_DEBUG, "a11y: %s of %s %s failed: %s", read_names[c->kind], c->bus,
			c->path, ename);
		/* A field the app cannot answer for is recorded as empty, so the
		 * node still completes: the walker reads the same error and prints
		 * the same empty value. */
		switch (c->kind) {
		case R_TEXT:
			n->have |= HAVE_TEXT;
			break;
		case R_EXTENTS:
			/* No extents to report: the walker prints the same `ext=-`. */
			if (n->extents_ok) {
				n->extents_ok = false;
				a->gen++;
				unsettle(a);
			}
			n->have |= HAVE_EXTENTS;
			break;
		case R_IFACES:
			n->component = false;
			n->have |= HAVE_IFACES | HAVE_TEXT | HAVE_EXTENTS;
			break;
		case R_KIDS:
			n->have |= HAVE_KIDS;
			break;
		case R_ROLE:
			set_role(s, n, n->role);
			break;
		case R_COUNT:
			count_reply(s, n, 0, false);
			break;
		case R_ROW:
			row_reply(s, n, c->steps, "", ATSPI_NULL_PATH);
			return;
		case R_ATTRS:
			n->pos_in_set = n->set_size = n->item_count = 0;
			n->markup = true; /* it would not say (a11y_norm.h) */
			n->says_alert = false;
			break;
		case R_NROWS:
			n->n_rows = 0;
			break;
		case R_STATES:
			n->have |= HAVE_STATES;
			break;
		case R_NAME:
			n->have |= HAVE_NAME;
			break;
		case R_DESC:
			n->have |= HAVE_DESC;
			break;
		case R_PARENT:
		case R_FOCUS:
			break; /* climb_reply's, and quiet: never here */
		}
		late_arm(s, n);
		a->dirty = true;
		return;
	}

	int r = 0;
	switch (c->kind) {
	case R_ROLE: {
		uint32_t role = 0;
		r = sd_bus_message_read(m, "u", &role);
		set_role(s, n, r >= 0 ? role : n->role);
		break;
	}
	case R_ATTRS: {
		uint32_t pos = 0, set = 0, items = 0;
		bool markup = false, says_alert = false;
		r = sd_bus_message_enter_container(m, 'a', "{ss}");
		while (r > 0 && (r = sd_bus_message_enter_container(m, 'e', "ss")) > 0) {
			const char *k = NULL, *v = NULL;
			r = sd_bus_message_read(m, "ss", &k, &v);
			if (r <= 0) {
				break;
			}
			if (strcmp(k, "posinset") == 0) {
				pos = parse_count(v);
			} else if (strcmp(k, "setsize") == 0) {
				set = parse_count(v);
			} else if (strcmp(k, "child-item-count") == 0) {
				items = parse_count(v);
			} else if (strcmp(k, "tag") == 0) {
				markup = true; /* only a browser says what element a node is */
			} else if (strcmp(k, "xml-roles") == 0) {
				says_alert = vitrin_a11y_says_alert(v);
			}
			r = sd_bus_message_exit_container(m);
			r = r < 0 ? r : 1;
		}
		markup |= r < 0;
		if (pos == n->pos_in_set && set == n->set_size && items == n->item_count &&
				markup == n->markup && says_alert == n->says_alert && r >= 0) {
			return; /* nothing new costs no push */
		}
		n->pos_in_set = pos;
		n->set_size = set;
		n->item_count = items;
		n->markup = markup;
		n->says_alert = says_alert;
		a->gen++;
		if (c->sweep) {
			relayout_arm(s); /* the other rows of its list, if it spoke for them */
		}
		break;
	}
	case R_NROWS: {
		int32_t rows = 0;
		r = sd_bus_message_read(m, "v", "i", &rows);
		rows = r > 0 && rows > 0 ? rows : 0;
		if ((uint32_t)rows == n->n_rows && r >= 0) {
			return;
		}
		n->n_rows = (uint32_t)rows;
		a->gen++;
		break;
	}
	case R_COUNT: {
		int32_t count = 0;
		r = sd_bus_message_read(m, "v", "i", &count);
		count_reply(s, n, r > 0 && count > 0 ? (uint32_t)count : 0, c->quiet);
		if (r >= 0) {
			return;
		}
		break;
	}
	case R_ROW: {
		const char *bus = NULL, *path = NULL;
		r = sd_bus_message_read(m, "(so)", &bus, &path);
		row_reply(s, n, c->steps, r > 0 ? bus : "", r > 0 ? path : ATSPI_NULL_PATH);
		return;
	}
	case R_STATES:
	case R_FOCUS: {
		const void *data = NULL;
		size_t size = 0;
		uint32_t st[2] = {0, 0};
		r = sd_bus_message_read_array(m, 'u', &data, &size);
		if (r >= 0) {
			memcpy(st, data, size < sizeof(st) ? size : sizeof(st));
			/* An answer to R_FOCUS asks for no other: one that changes each
			 * time it is asked would never end. */
			a->focus_came |= c->kind == R_STATES &&
				(st[0] & ~n->states[0] & 1u << STATE_FOCUSED) != 0;
			if (!(n->have & HAVE_STATES) || memcmp(st, n->states, sizeof(st)) != 0) {
				memcpy(n->states, st, sizeof(st));
				a->gen++;
			} else if (c->quiet) {
				return; /* nothing new costs no push */
			}
		}
		n->have |= HAVE_STATES;
		break;
	}
	case R_NAME:
	case R_DESC: {
		const char *v = NULL;
		r = sd_bus_message_enter_container(m, 'v', "s");
		if (r > 0) {
			r = sd_bus_message_read(m, "s", &v);
		}
		if (r > 0 && set_string(a, c->kind == R_NAME ? &n->name : &n->desc, v)) {
			a->gen++;
		}
		n->have |= c->kind == R_NAME ? HAVE_NAME : HAVE_DESC;
		break;
	}
	case R_IFACES: {
		bool text = false, component = false, table = false;
		r = sd_bus_message_enter_container(m, 'a', "s");
		while (r > 0) {
			const char *iface = NULL;
			r = sd_bus_message_read(m, "s", &iface);
			if (r > 0 && strcmp(iface, ATSPI_IFACE_TEXT) == 0) {
				text = true;
			} else if (r > 0 && strcmp(iface, ATSPI_IFACE_COMPONENT) == 0) {
				component = true;
			} else if (r > 0 && strcmp(iface, ATSPI_IFACE_TABLE) == 0) {
				table = true;
			}
		}
		if (table && !n->table && vitrin_a11y_is_list(n->role)) {
			issue(s, n->bus, n->path, R_NROWS);
		}
		n->table = table;
		n->text_iface = text;
		n->component = component;
		n->have |= HAVE_IFACES;
		if (text) {
			issue(s, n->bus, n->path, R_TEXT);
		} else {
			n->have |= HAVE_TEXT;
		}
		if (component) {
			issue(s, n->bus, n->path, R_EXTENTS);
		} else {
			if (n->extents_ok) {
				n->extents_ok = false;
				a->gen++;
			}
			n->have |= HAVE_EXTENTS;
		}
		break;
	}
	case R_EXTENTS: {
		int32_t e[4] = {0, 0, 0, 0};
		r = sd_bus_message_read(m, "(iiii)", &e[0], &e[1], &e[2], &e[3]);
		bool moved = r > 0 && (!n->extents_ok || memcmp(e, n->ext, sizeof(e)) != 0);
		if (moved) {
			if (n->extents_ok && (on_output(s, n->ext) || on_output(s, e))) {
				ask_moved(s, n, c->sweep);
				n->restate = c->sweep;
			}
			memcpy(n->ext, e, sizeof(e));
			n->extents_ok = true;
			a->gen++;
			unsettle(a);
			if (c->sweep) {
				a->moved++;
			}
		}
		n->have |= HAVE_EXTENTS;
		bool marked = false;
		if (c->sweep && r > 0) {
			/* IN TRANSITION (a11y.h): marked by a move, settled by
			 * VITRIN_A11Y_SETTLE_READS still reads in a row, of the ones
			 * the app was free to draw before. */
			if (moved) {
				n->still = 0;
				if (!n->moving) {
					n->moving = marked = true;
					a->transitions++;
				}
			} else if (n->moving && a->sweep_counts &&
					++n->still >= VITRIN_A11Y_SETTLE_READS) {
				n->moving = false;
				n->still = 0;
				marked = true;
				a->settled++;
				if (n->restate) {
					n->restate = false;
					ask_moved(s, n, true);
				}
			}
			if (marked) {
				a->gen++;
			}
		}
		if (c->sweep && r > 0 && !moved && !marked) {
			return; /* a sweep that finds nothing moved costs no push */
		}
		break;
	}
	case R_TEXT: {
		const char *v = NULL;
		r = sd_bus_message_read(m, "s", &v);
		if (r > 0) {
			bool cut = strlen(v) > VITRIN_A11Y_MAX_STRING;
			bool set = set_string(a, &n->text, v);
			if (set || cut != n->text_cut) {
				n->text_cut = cut;
				n->text_new = true;
				a->gen++;
			}
		}
		n->have |= HAVE_TEXT;
		break;
	}
	case R_KIDS:
		r = read_kids(s, n, m);
		break;
	case R_PARENT:
		break; /* climb_reply's, never here */
	}
	if (r < 0) {
		a->errors++;
		wlr_log(WLR_ERROR, "a11y: %s %s answered a read with a reply the collector could "
				   "not parse (%s)",
			c->bus, c->path, strerror(-r));
	}
	if (c->kind != R_KIDS) { /* read_kids may have freed `n` */
		late_arm(s, n);
	}
	a->dirty = true;
}

/* ---- the climb (a11y.h, "UNANNOUNCED CHILDREN") ---- */

/* Re-read a node the mirror holds, every field and its child list, because
 * a node under it signalled without ever having been announced. What the
 * new list names is walked by read_kids, as at a first walk. */
static void refresh(struct vitrin_shim *s, struct vitrin_a11y_node *n) {
	if (n->refreshing) {
		return; /* a re-read is already on its way; it will see this too */
	}
	n->refreshing = true;
	n->distrust = true;
	s->a11y.refreshes++;
	wlr_log(WLR_DEBUG, "a11y: re-reading %s %s whole: a node under it signalled unannounced",
		n->bus, n->path);
	fetch_node(s, n);
}

/* A signal from (bus, path), a node the mirror does not hold: start a climb
 * from it towards the nearest ancestor the mirror does hold. Only for an
 * app whose root the collector has walked; before the walk, an unknown node
 * is every node, and the walk will read it anyway. */
static void climb_from(struct vitrin_shim *s, const char *bus, const char *path) {
	struct vitrin_a11y *a = &s->a11y;
	const struct vitrin_a11y_bus *b = &s->a11y_bus;
	bool walked = false;
	for (size_t i = 0; i < b->n_plugs && !walked; i++) {
		walked = strcmp(b->plugs[i].bus_name, bus) == 0 &&
			 lookup(a, b->plugs[i].bus_name, b->plugs[i].path) != NULL;
	}
	if (!walked) {
		return;
	}
	if (a->climbs >= VITRIN_A11Y_MAX_CLIMBS) {
		if (!a->climb_cap_logged) {
			wlr_log(WLR_INFO, "a11y: %d climbs already under way; a signal from %s %s "
					  "starts none (logged once)",
				VITRIN_A11Y_MAX_CLIMBS, bus, path);
			a->climb_cap_logged = true;
		}
		return;
	}
	a->climbs++;
	enqueue(s, bus, path, R_PARENT, 0, 0, false);
}

/* One step of a climb: the app's answer to "who is your parent". */
static void climb_reply(struct vitrin_shim *s, struct a11y_read *c, sd_bus_message *m) {
	struct vitrin_a11y *a = &s->a11y;
	if (sd_bus_message_is_method_error(m, NULL)) {
		const sd_bus_error *e = sd_bus_message_get_error(m);
		if (e != NULL && e->name != NULL &&
				strcmp(e->name, "org.freedesktop.DBus.Error.LimitsExceeded") == 0 &&
				c->retries < VITRIN_A11Y_MAX_RETRIES) {
			a->retries++;
			enqueue(s, c->bus, c->path, R_PARENT, c->retries + 1, c->steps, false);
			return; /* the climb goes on */
		}
		a->errors++;
		if (a->climbs > 0) {
			a->climbs--;
		}
		return;
	}
	const char *pbus = NULL, *ppath = NULL;
	int r = sd_bus_message_enter_container(m, 'v', "(so)");
	if (r > 0) {
		r = sd_bus_message_read(m, "(so)", &pbus, &ppath);
	}
	if (a->climbs > 0) {
		a->climbs--;
	}
	if (r <= 0) {
		a->errors++;
		return;
	}
	/* A parent on another connection is the desktop's (the registry's), or
	 * another app's: no node of this app above it can be in the mirror. */
	if (strcmp(pbus, c->bus) != 0 || is_null_ref(ppath)) {
		return;
	}
	struct vitrin_a11y_node *n = lookup(a, pbus, ppath);
	if (n != NULL && n->unread > 0) {
		recheck(s, n); /* most likely one of the children not read yet */
		return;
	}
	if (n != NULL) {
		refresh(s, n);
		return;
	}
	if (c->steps + 1 >= A11Y_MAX_DEPTH) {
		return; /* deeper than any tree the mirror keeps */
	}
	a->climbs++;
	enqueue(s, pbus, ppath, R_PARENT, 0, c->steps + 1, false);
}

static int on_read_reply(sd_bus_message *m, void *userdata, sd_bus_error *ret_error) {
	(void)ret_error;
	struct a11y_read *c = userdata;
	struct vitrin_shim *s = c->s;
	struct vitrin_a11y *a = &s->a11y;
	if (a->inflight > 0) {
		a->inflight--;
	}
	if (!c->quiet && a->pending > 0) {
		a->pending--;
	}
	if (c->kind == R_PARENT) {
		climb_reply(s, c, m);
	} else {
		apply_reply(s, c, m);
	}
	pump(s);
	return 0;
}

/* ---- part 3: signals ------------------------------------------------------ */

/* AT-SPI's state enumeration, in its wire order (the bit index GetState
 * reports), spelled the way a state-changed signal names the state. The
 * bridge names a state by ATK's spelling, which differs in one place:
 * ATSPI_STATE_IS_DEFAULT is ATK's "default". */
static const char *const state_names[] = {
	"invalid", "active", "armed", "busy", "checked", "collapsed", "defunct", "editable",
	"enabled", "expandable", "expanded", "focusable", "focused", "has-tooltip", "horizontal",
	"iconified", "modal", "multi-line", "multiselectable", "opaque", "pressed", "resizable",
	"selectable", "selected", "sensitive", "showing", "single-line", "stale", "transient",
	"vertical", "visible", "manages-descendants", "indeterminate", "required", "truncated",
	"animated", "invalid-entry", "supports-autocompletion", "selectable-text", "is-default",
	"visited", "checkable", "has-popup", "read-only",
};

static int state_index(const char *name) {
	if (strcmp(name, "default") == 0) {
		return 39;
	}
	for (size_t i = 0; i < sizeof(state_names) / sizeof(state_names[0]); i++) {
		if (strcmp(state_names[i], name) == 0) {
			return (int)i;
		}
	}
	return -1;
}

static bool has_prefix(const char *s, const char *prefix) {
	return strncmp(s, prefix, strlen(prefix)) == 0;
}

/* Byte offset of character `index` in UTF-8 `s`, or (size_t)-1 when `s`
 * has fewer characters. */
static size_t utf8_offset(const char *s, int32_t index) {
	if (index < 0) {
		return (size_t)-1;
	}
	size_t i = 0;
	for (int32_t k = 0; k < index; k++) {
		if (s[i] == '\0') {
			return (size_t)-1;
		}
		i++;
		while (((unsigned char)s[i] & 0xC0) == 0x80) {
			i++;
		}
	}
	return i;
}

static int32_t utf8_length(const char *s) {
	int32_t n = 0;
	for (; *s != '\0'; s++) {
		if (((unsigned char)*s & 0xC0) != 0x80) {
			n++;
		}
	}
	return n;
}

/* Apply text-changed to `n->text`. False when the payload does not fit the
 * mirror (an offset past the end, a deleted run that is not what the
 * mirror holds there, any edit of a text the mirror holds the start of):
 * the caller then re-reads the text instead. */
static bool apply_text(struct vitrin_a11y *a, struct vitrin_a11y_node *n, bool insert,
		int32_t offset, int32_t length, const char *chunk) {
	const char *cur = n->text != NULL ? n->text : "";
	size_t at = utf8_offset(cur, offset);
	if (n->text_cut || at == (size_t)-1 || utf8_length(chunk) != length) {
		return false;
	}
	size_t cur_len = strlen(cur), chunk_len = strlen(chunk);
	char *next;
	if (insert) {
		if (cur_len + chunk_len > VITRIN_A11Y_MAX_STRING) {
			return false;
		}
		next = malloc(cur_len + chunk_len + 1);
		if (next == NULL) {
			return false;
		}
		memcpy(next, cur, at);
		memcpy(next + at, chunk, chunk_len);
		memcpy(next + at + chunk_len, cur + at, cur_len - at + 1);
	} else {
		if (cur_len - at < chunk_len || memcmp(cur + at, chunk, chunk_len) != 0) {
			return false;
		}
		next = malloc(cur_len - chunk_len + 1);
		if (next == NULL) {
			return false;
		}
		memcpy(next, cur, at);
		memcpy(next + at, cur + at + chunk_len, cur_len - at - chunk_len + 1);
	}
	free(n->text);
	n->text = next;
	n->text_new = true;
	(void)a;
	return true;
}

static bool ref_equal(const struct a11y_ref *ref, const char *bus, const char *path) {
	return strcmp(ref->bus, bus) == 0 && strcmp(ref->path, path) == 0;
}

/* children-changed: "add"/"remove" (with an optional "/system" suffix),
 * detail1 the index, any_data the child as (so). */
static bool apply_children(struct vitrin_shim *s, struct vitrin_a11y_node *n, const char *kind,
		int32_t index, const char *bus, const char *path) {
	struct vitrin_a11y *a = &s->a11y;
	if (is_null_ref(path)) {
		return false;
	}
	if (has_prefix(kind, "add")) {
		for (size_t i = 0; i < n->n_kids; i++) {
			if (ref_equal(&n->kids[i], bus, path)) {
				return false;
			}
		}
		if (index > 0 && (size_t)index > n->n_kids && (size_t)index <= n->n_kids + n->unread) {
			n->unread++; /* past what has been read of it */
			return true;
		}
		if (index < 0 || (size_t)index > n->n_kids) {
			return false;
		}
		struct a11y_ref *grown = realloc(n->kids, (n->n_kids + 1) * sizeof(*grown));
		if (grown == NULL) {
			return false;
		}
		n->kids = grown;
		char *b = strdup(bus), *p = strdup(path);
		if (b == NULL || p == NULL) {
			free(b);
			free(p);
			return false;
		}
		memmove(&n->kids[index + 1], &n->kids[index],
			(n->n_kids - (size_t)index) * sizeof(*n->kids));
		n->kids[index].bus = b;
		n->kids[index].path = p;
		n->n_kids++;
		adopt(s, bus, path);
		return true;
	}
	if (has_prefix(kind, "remove")) {
		/* The index must name the child the payload names: a mirror whose
		 * order has drifted from the app's is re-read, not patched. */
		size_t rows = count_rows(a, n);
		if (index >= 0 && (size_t)index >= n->n_kids && (size_t)index < n->n_kids + n->unread) {
			n->unread--;
			rows_left(a, n, rows);
			return true;
		}
		if (index < 0 || (size_t)index >= n->n_kids || !ref_equal(&n->kids[index], bus, path)) {
			return false;
		}
		free(n->kids[index].bus);
		free(n->kids[index].path);
		memmove(&n->kids[index], &n->kids[index + 1],
			(n->n_kids - (size_t)index - 1) * sizeof(*n->kids));
		n->n_kids--;
		rows_left(a, n, rows);
		sweep(s);
		return true;
	}
	return false;
}

/* The signal's kind, fit for the log: the app chose those bytes, and a
 * newline in them would forge a log line that acceptance scripts grep. */
static const char *loggable(const char *kind, char out[static 65]) {
	size_t i = 0;
	for (; kind[i] != '\0' && i < 64; i++) {
		unsigned char c = (unsigned char)kind[i];
		out[i] = c < 0x20 || c == 0x7f ? '?' : (char)c;
	}
	out[i] = '\0';
	return out;
}

static int on_event(sd_bus_message *m, void *userdata, sd_bus_error *ret_error) {
	(void)ret_error;
	struct vitrin_shim *s = userdata;
	struct vitrin_a11y *a = &s->a11y;
	const char *member = sd_bus_message_get_member(m);
	const char *sender = sd_bus_message_get_sender(m);
	const char *path = sd_bus_message_get_path(m);
	if (member == NULL || sender == NULL || path == NULL) {
		return 0;
	}
	a->signals++;
	const char *kind = NULL;
	int32_t d1 = 0, d2 = 0;
	if (sd_bus_message_read(m, "sii", &kind, &d1, &d2) < 0) {
		a->ignored++;
		return 0;
	}
	char safe[65];
	struct vitrin_a11y_node *n = lookup(a, sender, path);
	if (n == NULL) {
		a->ignored++;
		wlr_log(WLR_DEBUG, "a11y: %s:%s from %s %s: no such node in the mirror", member,
			loggable(kind, safe), sender, path);
		climb_from(s, sender, path);
		return 0;
	}
	char type = 0;
	const char *contents = NULL;
	if (sd_bus_message_peek_type(m, &type, &contents) <= 0 || type != 'v' || contents == NULL) {
		a->ignored++;
		return 0;
	}

	bool applied = false;
	if (strcmp(member, "ChildrenChanged") == 0) {
		if (!(n->have & HAVE_KIDS)) {
			a->ignored++;
			return 0;
		}
		const char *cbus = NULL, *cpath = NULL;
		if (strcmp(contents, "(so)") == 0 && sd_bus_message_enter_container(m, 'v', "(so)") > 0 &&
				sd_bus_message_read(m, "(so)", &cbus, &cpath) > 0) {
			/* `n` may be freed by a sweep inside apply_children; its key is
			 * copied first so a failed apply can still refetch. */
			char *nb = strdup(sender), *np = strdup(path);
			applied = apply_children(s, n, kind, d1, cbus, cpath);
			struct vitrin_a11y_node *still =
				nb != NULL && np != NULL ? lookup(a, nb, np) : NULL;
			if (!applied && still != NULL) {
				still->distrust = true;
				refetch(s, still, kids_read(still));
			} else if (applied && still != NULL && has_prefix(kind, "add")) {
				/* An add can stand for a replacement whose removal the
				 * app never sent (a11y.h, SILENT REMOVALS). */
				recheck(s, still);
			}
			if (still != NULL) {
				retext(s, still);
			}
			free(nb);
			free(np);
		} else {
			n->distrust = true;
			refetch(s, n, kids_read(n));
			retext(s, n);
		}
	} else if (strcmp(member, "StateChanged") == 0) {
		if (!(n->have & HAVE_STATES)) {
			a->ignored++;
			return 0;
		}
		int idx = state_index(kind);
		/* Disabled and hidden are read from the ABSENCE of two states each
		 * (a11y_norm.c: neither enabled nor sensitive; not visible), and a
		 * toolkit may announce only one of a pair: Firefox ESR, disabling a
		 * button from script, leaves the other bit set here and the node
		 * never reads disabled. So a change to either re-reads the set. */
		if (idx < 0 || idx == 8 /* enabled */ || idx == 24 /* sensitive */ ||
				idx == 25 /* showing */ || idx == 30 /* visible */) {
			refetch(s, n, R_STATES);
		} else {
			uint32_t bit = 1u << (idx % 32);
			uint32_t *word = &n->states[idx / 32];
			*word = d1 != 0 ? (*word | bit) : (*word & ~bit);
			applied = true;
			a->focus_came |= idx == STATE_FOCUSED && d1 != 0;
		}
	} else if (strcmp(member, "TextChanged") == 0) {
		if (!(n->have & HAVE_TEXT) || !n->text_iface) {
			a->ignored++;
			return 0;
		}
		const char *chunk = NULL;
		bool insert = has_prefix(kind, "insert");
		bool del = has_prefix(kind, "delete");
		if ((insert || del) && strcmp(contents, "s") == 0 &&
				sd_bus_message_enter_container(m, 'v', "s") > 0 &&
				sd_bus_message_read(m, "s", &chunk) > 0) {
			applied = apply_text(a, n, insert, d1, d2, chunk);
			/* U+FFFC stands for an embedded child in a hypertext: one
			 * entering or leaving the text is one entering or leaving
			 * the child list, announced or not (a11y.h). */
			if (strstr(chunk, OBJECT_REPLACEMENT) != NULL) {
				recheck(s, n);
			}
		}
		if (!applied) {
			refetch(s, n, R_TEXT);
		}
	} else if (strcmp(member, "BoundsChanged") == 0) {
		/* The payload's rectangle is in whatever coordinates the bridge
		 * chose (at-spi2-atk: the screen's), so it never fits the mirror:
		 * the signal is a cue to re-read the extents in the window's. */
		if (!(n->have & HAVE_EXTENTS) || !n->component) {
			a->ignored++;
			return 0;
		}
		refetch(s, n, R_EXTENTS);
	} else if (strcmp(member, "PropertyChange") == 0) {
		bool name = strcmp(kind, "accessible-name") == 0;
		bool desc = strcmp(kind, "accessible-description") == 0;
		bool role = strcmp(kind, "accessible-role") == 0;
		unsigned need = name ? HAVE_NAME : desc ? HAVE_DESC : role ? HAVE_ROLE : 0;
		if (need == 0) {
			a->ignored++; /* a property the mirror does not carry */
			return 0;
		}
		if (!(n->have & need)) {
			a->ignored++;
			return 0;
		}
		if ((name || desc) && strcmp(contents, "s") == 0) {
			const char *v = NULL;
			if (sd_bus_message_enter_container(m, 'v', "s") > 0 &&
					sd_bus_message_read(m, "s", &v) > 0) {
				set_string(a, name ? &n->name : &n->desc, v);
				applied = true;
			}
		} else if (role && strcmp(contents, "u") == 0) {
			uint32_t v = 0;
			if (sd_bus_message_enter_container(m, 'v', "u") > 0 &&
					sd_bus_message_read(m, "u", &v) > 0) {
				set_role(s, n, v);
				applied = true;
			}
		}
		if (!applied) {
			refetch(s, n, name ? R_NAME : desc ? R_DESC : R_ROLE);
		}
	} else {
		a->ignored++;
		return 0;
	}
	if (applied) {
		a->applied++;
		a->gen++;
		a->dirty = true;
	}
	wlr_log(WLR_DEBUG, "a11y: %s:%s from %s %s d1=%d d2=%d: %s", member, loggable(kind, safe),
		sender, path, d1, d2, applied ? "applied" : "refetched");
	return 0;
}

static const char *const event_members[] = {
	"ChildrenChanged",
	"StateChanged",
	"TextChanged",
	"PropertyChange",
	"BoundsChanged",
};

bool vitrin_a11y_init(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	a->dump_path = s->cfg.a11y_mirror;
	sd_bus *conn = s->a11y_bus.bus;
	if (conn == NULL) {
		return true;
	}
	for (size_t i = 0; i < sizeof(event_members) / sizeof(event_members[0]); i++) {
		int r = sd_bus_match_signal(conn, NULL, NULL, NULL, ATSPI_IFACE_EVENT_OBJECT,
			event_members[i], on_event, s);
		if (r < 0) {
			wlr_log(WLR_ERROR, "a11y: cannot subscribe to %s.%s (%s)",
				ATSPI_IFACE_EVENT_OBJECT, event_members[i], strerror(-r));
			return false;
		}
	}
	a->late_timer = wl_event_loop_add_timer(s->loop, on_late_timer, s);
	if (a->late_timer == NULL) {
		wlr_log(WLR_ERROR, "a11y: cannot add the late re-read's timer to the event loop");
		return false;
	}
	a->relayout_timer = wl_event_loop_add_timer(s->loop, on_relayout_timer, s);
	if (a->relayout_timer == NULL) {
		wlr_log(WLR_ERROR, "a11y: cannot add the relayout sweep's timer to the event loop");
		return false;
	}
	a->active = true;
	wlr_log(WLR_INFO, "a11y: collector subscribed to children-changed, state-changed, "
			  "text-changed, property-change, bounds-changed; mirror dump %s",
		a->dump_path != NULL ? a->dump_path : "off");
	return true;
}

static void walk_root(struct vitrin_shim *s, const char *bus, const char *path) {
	struct vitrin_a11y *a = &s->a11y;
	if (!a->active || lookup(a, bus, path) != NULL) {
		return;
	}
	struct vitrin_a11y_node *n = insert(a, bus, path);
	if (n == NULL) {
		return;
	}
	a->walks++;
	wlr_log(WLR_INFO, "a11y: walking %s %s", bus, path);
	fetch_node(s, n);
}

void vitrin_a11y_root_embedded(struct vitrin_shim *s, const char *bus, const char *path) {
	if (s->a11y.mapped) {
		walk_root(s, bus, path);
	}
}

void vitrin_a11y_root_removed(struct vitrin_shim *s) {
	sweep(s);
}

void vitrin_a11y_surface_mapped(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (a->mapped) {
		return;
	}
	a->mapped = true;
	const struct vitrin_a11y_bus *b = &s->a11y_bus;
	for (size_t i = 0; i < b->n_plugs; i++) {
		walk_root(s, b->plugs[i].bus_name, b->plugs[i].path);
	}
}

/* ---- part 5: the dump ----------------------------------------------------- */

/* The comparison format, shared with shim/tests/a11y_walk.py and written
 * there independently:
 *
 *   # a11y-mirror gen=.. pending=.. signals=.. applied=.. ignored=..
 *     refetches=.. settles=.. lates=.. rechecks=.. silent_drops=.. walks=..
 *     pushes=.. errors=.. relayouts=.. moved=.. transitions=.. settled=..
 *     restates=.. (one line)
 *   then, for each embedded root in (bus, path) byte order, its subtree in
 *   child order, one node per line, indented two spaces per level:
 *   <bus> <path> role=<u> states=<8 hex>.<8 hex> name=<q> desc=<q> text=<q|->
 *     ext=<x>,<y>,<w>,<h>|- [rows=<posinset>,<setsize>,<child-item-count>,<NRows>,<0|1>] [alert=<0|1>]
 *
 * <q> is the string in double quotes with `"` and `\` backslash-escaped and
 * every byte below 0x20 written \u00XX; every other byte is copied as is.
 * `text=-` means the node has no Text interface. `ext` is GetExtents in
 * window coordinates, four decimal integers; `ext=-` means the node has no
 * Component interface or answered GetExtents with an error. `rows` is on a list
 * and on a row of one (vitrin_a11y_is_list, _is_row): what it says of how many
 * rows there are, 0 for what it does not say, and 1 for an element of a web page
 * or a node that would not answer. On the rows of a web page's list that has no
 * more than it has drawn, they may be old: they are not sent. `alert` is on a
 * node of AT-SPI's role `alert`: whether its `xml-roles` names one. A field the
 * mirror has no value for prints `?` -- which never matches a walk, and cannot appear in
 * a dump written at a push, because a push waits for every read. */
static void put_quoted(FILE *f, const char *v) {
	fputc('"', f);
	for (const unsigned char *p = (const unsigned char *)v; *p != '\0'; p++) {
		if (*p == '"' || *p == '\\') {
			fputc('\\', f);
			fputc(*p, f);
		} else if (*p < 0x20) {
			fprintf(f, "\\u%04x", *p);
		} else {
			fputc(*p, f);
		}
	}
	fputc('"', f);
}

static void dump_node(FILE *f, struct vitrin_a11y *a, const char *bus, const char *path, int depth) {
	for (int i = 0; i < depth; i++) {
		fputs("  ", f);
	}
	struct vitrin_a11y_node *n = lookup(a, bus, path);
	fprintf(f, "%s %s", bus, path);
	if (n == NULL || depth > A11Y_MAX_DEPTH) {
		fputs(" ?\n", f);
		return;
	}
	if (n->have & HAVE_ROLE) {
		fprintf(f, " role=%u", n->role);
	} else {
		fputs(" role=?", f);
	}
	if (n->have & HAVE_STATES) {
		fprintf(f, " states=%08x.%08x", n->states[0], n->states[1]);
	} else {
		fputs(" states=?", f);
	}
	fputs(" name=", f);
	if (n->have & HAVE_NAME) {
		put_quoted(f, n->name != NULL ? n->name : "");
	} else {
		fputc('?', f);
	}
	fputs(" desc=", f);
	if (n->have & HAVE_DESC) {
		put_quoted(f, n->desc != NULL ? n->desc : "");
	} else {
		fputc('?', f);
	}
	fputs(" text=", f);
	if (!(n->have & HAVE_TEXT)) {
		fputc('?', f);
	} else if (!n->text_iface) {
		fputc('-', f);
	} else {
		put_quoted(f, n->text != NULL ? n->text : "");
	}
	fputs(" ext=", f);
	if (!(n->have & HAVE_EXTENTS)) {
		fputc('?', f);
	} else if (!n->extents_ok) {
		fputc('-', f);
	} else {
		fprintf(f, "%d,%d,%d,%d", n->ext[0], n->ext[1], n->ext[2], n->ext[3]);
	}
	if (vitrin_a11y_is_list(n->role) || vitrin_a11y_is_row(n->role)) {
		fprintf(f, " rows=%u,%u,%u,%u,%d", n->pos_in_set, n->set_size, n->item_count, n->n_rows,
			n->markup);
	}
	if (vitrin_a11y_is_alert(n->role)) {
		fprintf(f, " alert=%d", n->says_alert);
	}
	fputc('\n', f);
	for (size_t i = 0; i < n->n_kids; i++) {
		dump_node(f, a, n->kids[i].bus, n->kids[i].path, depth + 1);
	}
}

static int cmp_plug(const void *x, const void *y) {
	const struct vitrin_a11y_plug *p = x, *q = y;
	int c = strcmp(p->bus_name, q->bus_name);
	return c != 0 ? c : strcmp(p->path, q->path);
}

static void write_dump(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	const struct vitrin_a11y_bus *b = &s->a11y_bus;
	char tmp[4096];
	if (snprintf(tmp, sizeof(tmp), "%s.tmp", a->dump_path) >= (int)sizeof(tmp)) {
		return;
	}
	FILE *f = fopen(tmp, "w");
	if (f == NULL) {
		wlr_log(WLR_ERROR, "a11y: cannot write the mirror dump %s: %s", tmp, strerror(errno));
		return;
	}
	fprintf(f,
		"# a11y-mirror gen=%llu pending=%u signals=%llu applied=%llu ignored=%llu "
		"refetches=%llu settles=%llu lates=%llu rechecks=%llu silent_drops=%llu walks=%llu "
		"pushes=%llu errors=%llu relayouts=%llu moved=%llu transitions=%llu settled=%llu "
		"restates=%llu\n",
		(unsigned long long)a->gen, a->pending, (unsigned long long)a->signals,
		(unsigned long long)a->applied, (unsigned long long)a->ignored,
		(unsigned long long)a->refetches, (unsigned long long)a->settles,
		(unsigned long long)a->lates, (unsigned long long)a->rechecks,
		(unsigned long long)a->silent_drops,
		(unsigned long long)a->walks,
		(unsigned long long)a->pushes, (unsigned long long)a->errors,
		(unsigned long long)a->relayouts, (unsigned long long)a->moved,
		(unsigned long long)a->transitions, (unsigned long long)a->settled,
		(unsigned long long)a->restates);
	struct vitrin_a11y_plug roots[VITRIN_A11Y_MAX_PLUGS];
	size_t n_roots = b->n_plugs;
	memcpy(roots, b->plugs, n_roots * sizeof(roots[0]));
	qsort(roots, n_roots, sizeof(roots[0]), cmp_plug);
	for (size_t i = 0; i < n_roots; i++) {
		if (lookup(a, roots[i].bus_name, roots[i].path) != NULL) {
			dump_node(f, a, roots[i].bus_name, roots[i].path, 0);
		}
	}
	if (fclose(f) != 0 || rename(tmp, a->dump_path) != 0) {
		wlr_log(WLR_ERROR, "a11y: cannot publish the mirror dump %s: %s", a->dump_path,
			strerror(errno));
	}
}

/* ---- part 4: the push ----------------------------------------------------- */

/* THE SNAPSHOT (P2.1.5): the mirror flattened into depth-first preorder,
 * the shape a11y_norm.h serializes. The rules match the dump's (part 5)
 * and tests/a11y_normalize.c's reading of a dump, so a recorded dump
 * replays to the bytes the shim pushed:
 *
 *   - the roots are the embedded roots the mirror holds, in (bus, path)
 *     byte order; one root is the tree's root, and several are the
 *     children of a synthetic `application` node, the one root a payload
 *     may have;
 *   - a node reached a second time (an app can name one child twice, or
 *     loop) is kept where it was first reached and dropped after, since a
 *     payload is a tree; so is anything deeper than A11Y_MAX_DEPTH;
 *   - a child the app has and the snapshot does not (deeper than that, past
 *     the mirror's bound, not read yet) is counted on its parent. */
struct snap {
	struct vitrin_a11y *a;
	struct vitrin_atspi_node *nodes;
	uint32_t *kids;
	size_t n, kp;
	bool failed; /* memory ran out cutting a text into runs */
};

static uint32_t snap_visit(struct snap *sn, struct vitrin_a11y_node *m, int depth) {
	uint32_t idx = (uint32_t)sn->n++;
	m->mark = true;
	struct vitrin_atspi_node *out = &sn->nodes[idx];
	out->role = (m->have & HAVE_ROLE) ? m->role : 0;
	out->states[0] = m->states[0];
	out->states[1] = m->states[1];
	out->name = m->name;
	out->desc = m->desc;
	if (m->text_iface) {
		out->text = m->text != NULL ? m->text : "";
		if (m->text_new && !vitrin_text_runs_update(&m->runs, m->text, m->text_cut)) {
			sn->failed = true;
		} else {
			m->text_new = false;
		}
		out->runs = &m->runs;
	}
	out->has_extents = m->extents_ok;
	memcpy(out->extents, m->ext, sizeof(out->extents));
	out->in_transition = m->moving && m->extents_ok;
	out->bus = m->bus;
	out->path = m->path;
	out->pos_in_set = m->pos_in_set;
	out->set_size = m->set_size;
	out->item_count = m->item_count;
	out->n_rows = m->n_rows;
	out->markup = m->markup;
	out->says_alert = m->says_alert;
	out->omitted = (uint32_t)m->unread;
	uint32_t *kids = &sn->kids[sn->kp];
	sn->kp += m->n_kids;
	size_t nk = 0;
	for (size_t i = 0; i < m->n_kids; i++) {
		struct vitrin_a11y_node *c = lookup(sn->a, m->kids[i].bus, m->kids[i].path);
		if (c == NULL || (depth >= A11Y_MAX_DEPTH && !c->mark)) {
			out->omitted++;
		} else if (!c->mark) {
			kids[nk++] = snap_visit(sn, c, depth + 1);
		}
	}
	sn->nodes[idx].kids = kids;
	sn->nodes[idx].n_kids = nk;
	return idx;
}

/* DESCRIBED (a11y.h): which nodes the tree holds, how they nest and where
 * they are, and nothing else, so that a push that changes only words or
 * states does not end what a sweep established. */
static uint64_t layout_digest(const struct snap *sn) {
	uint64_t h = 14695981039346656037ull;
	for (size_t i = 0; i < sn->n; i++) {
		const struct vitrin_atspi_node *n = &sn->nodes[i];
		h ^= n->bus != NULL ? key_hash(n->bus, n->path) : 0;
		h *= 1099511628211ull;
		const uint32_t v[6] = {
			(uint32_t)n->n_kids, n->has_extents,
			(uint32_t)n->extents[0], (uint32_t)n->extents[1],
			(uint32_t)n->extents[2], (uint32_t)n->extents[3],
		};
		for (size_t j = 0; j < 6; j++) {
			h ^= v[j];
			h *= 1099511628211ull;
		}
	}
	return h;
}

/* Normalize the mirror and stage it for the next commit (upstream.c). */
static void push_tree(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	const struct vitrin_a11y_bus *b = &s->a11y_bus;
	struct vitrin_a11y_plug roots[VITRIN_A11Y_MAX_PLUGS];
	size_t n_roots = 0;
	for (size_t i = 0; i < b->n_plugs; i++) {
		if (lookup(a, b->plugs[i].bus_name, b->plugs[i].path) != NULL) {
			roots[n_roots++] = b->plugs[i];
		}
	}
	qsort(roots, n_roots, sizeof(roots[0]), cmp_plug);

	size_t total_kids = n_roots;
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *m = a->slots[i];
		if (m != NULL && m != TOMB) {
			m->mark = false;
			total_kids += m->n_kids;
		}
	}
	struct snap sn = {
		.a = a,
		.nodes = calloc(a->len + 1, sizeof(*sn.nodes)),
		.kids = calloc(total_kids + 1, sizeof(*sn.kids)),
	};
	uint8_t *payload = NULL;
	size_t len = 0, kept = 0;
	bool ok = sn.nodes != NULL && sn.kids != NULL;
	size_t rootless = b->n_plugs - n_roots; /* past the mirror's bound */
	if (ok && (n_roots > 1 || (n_roots == 1 && rootless > 0))) {
		/* The synthetic root: AT-SPI's own `application`, which maps to the
		 * schema's and, like every application object, carries no states. */
		sn.n = 1;
		sn.nodes[0].omitted = (uint32_t)rootless;
		sn.nodes[0].role = 75; /* ATSPI_ROLE_APPLICATION */
		sn.nodes[0].kids = sn.kids;
		sn.kp = n_roots;
		for (size_t i = 0; i < n_roots; i++) {
			struct vitrin_a11y_node *r = lookup(a, roots[i].bus_name, roots[i].path);
			if (!r->mark) {
				sn.kids[sn.nodes[0].n_kids++] = snap_visit(&sn, r, 0);
			}
		}
	} else if (ok && n_roots == 1) {
		snap_visit(&sn, lookup(a, roots[0].bus_name, roots[0].path), 0);
	}
	uint64_t layout = ok ? layout_digest(&sn) : 0;
	ok = ok && !sn.failed && vitrin_a11y_serialize(sn.nodes, sn.n, &payload, &len, &kept);
	free(sn.nodes);
	free(sn.kids);
	if (!ok) {
		a->errors++;
		wlr_log(WLR_ERROR, "a11y: out of memory normalizing the tree; not pushed");
		undescribe(s); /* the core keeps an older tree than the mirror */
		return;
	}
	if (kept < sn.n && !a->tree_cut_logged) {
		wlr_log(WLR_ERROR, "a11y: the tree is past the payload's bounds; pushing its "
				   "first %zu of %zu nodes",
			kept, sn.n);
		a->tree_cut_logged = true;
	}
	int fd = vitrin_upstream_tree_memfd(payload, len);
	free(payload);
	if (fd < 0) {
		a->errors++;
		wlr_log(WLR_ERROR, "a11y: cannot put the tree in a sealed memfd: %s", strerror(errno));
		undescribe(s);
		return;
	}
	a->trees++;
	a->described_said = false;
	if (layout != a->layout) {
		a->layout = layout;
		undescribe(s);
		relayout_arm(s);
	}
	vitrin_upstream_stage_tree(s, fd, (uint32_t)len, VITRIN_TREE_SOURCE_A11Y);
}


void vitrin_a11y_round_end(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	note_free(s); /* a read of this round may have found a node moved */
	ask_focused(s);
	if (a->pending > 0) {
		return;
	}
	if (a->dirty) {
		a->dirty = false;
		a->pushes++;
		push_tree(s);
		if (a->dump_path != NULL) {
			write_dump(s);
		}
	}
	read_parts(s);
	/* Every pushed tree needs the mark again: the core drops it with each
	 * tree it latches. */
	if (a->described && !a->described_said) {
		a->described_said = true;
		vitrin_upstream_set_described(s, true);
	}
	note_free(s); /* ... and the push may have started the count again */
}

/* ---- part 6: the reveal --------------------------------------------------- */

static int on_scroll_to_reply(sd_bus_message *m, void *userdata, sd_bus_error *ret_error) {
	(void)ret_error;
	struct vitrin_shim *s = userdata;
	if (s->a11y.reveals > 0) {
		s->a11y.reveals--;
	}
	const sd_bus_error *err = sd_bus_message_get_error(m);
	int scrolled = 0;
	if (err == NULL) {
		(void)sd_bus_message_read(m, "b", &scrolled);
	}
	wlr_log(WLR_DEBUG, "a11y: the app answered ScrollTo with %s",
		err != NULL ? err->name : scrolled ? "true" : "false");
	return 0;
}

const char *vitrin_a11y_reveal(struct vitrin_shim *s, const char *hex, size_t len) {
	/* The key is the bus name, a NUL and the path (a11y_norm.c), so with one
	 * more NUL it is two C strings. The key of a long text's run goes on after
	 * the path: a run is no object of the app's, and no_such_node below. */
	char key[VITRIN_TREE_MAX_SOURCE_KEY + 1];
	size_t n = vitrin_tree_key_from_hex(hex, len, (uint8_t *)key);
	if (n == 0) {
		return "malformed_key";
	}
	key[n] = '\0';
	size_t bus_len = strlen(key);
	if (bus_len + 1 >= n) {
		return "no_such_node"; /* not a key of this collector's (a native tree's) */
	}
	const char *bus = key, *path = key + bus_len + 1;
	const struct vitrin_a11y_node *node =
		bus_len + 1 + strlen(path) == n ? lookup(&s->a11y, bus, path) : NULL;
	if (node == NULL) {
		return "no_such_node";
	}
	if (!node->component) {
		return "no_component";
	}
	sd_bus *conn = s->a11y_bus.bus;
	if (conn == NULL) {
		return "no_bus";
	}
	if (s->a11y.reveals >= VITRIN_A11Y_MAX_REVEALS) {
		return "app_not_answering";
	}
	sd_bus_message *m = NULL;
	int r = sd_bus_message_new_method_call(conn, &m, bus, path, ATSPI_IFACE_COMPONENT,
		"ScrollTo");
	if (r >= 0) {
		r = sd_bus_message_append(m, "u", ATSPI_SCROLL_ANYWHERE);
	}
	if (r >= 0) {
		/* No timeout, or the bound above would not hold at the daemon (a11y.h). */
		r = sd_bus_call_async(conn, NULL, m, on_scroll_to_reply, s, UINT64_MAX);
	}
	sd_bus_message_unref(m);
	if (r < 0) {
		wlr_log(WLR_ERROR, "a11y: could not ask %s %s to scroll into view (%s)", bus, path,
			strerror(-r));
		return "bus_error";
	}
	s->a11y.reveals++;
	return NULL;
}

void vitrin_a11y_finish(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	for (size_t i = 0; i < a->cap; i++) {
		if (a->slots[i] != NULL && a->slots[i] != TOMB) {
			free_node(a, a->slots[i]);
		}
	}
	free(a->slots);
	a->slots = NULL;
	a->cap = a->len = a->tombs = 0;
	while (a->row_queue.head != NULL || a->queue.head != NULL) {
		struct a11y_queue *q = a->row_queue.head != NULL ? &a->row_queue : &a->queue;
		struct a11y_read *c = q->head;
		q->head = c->next;
		read_call_free(c);
	}
	a->row_queue.tail = a->queue.tail = NULL;
	if (a->late_timer != NULL) {
		wl_event_source_remove(a->late_timer);
		a->late_timer = NULL;
	}
	a->late_armed = false;
	if (a->relayout_timer != NULL) {
		wl_event_source_remove(a->relayout_timer);
		a->relayout_timer = NULL;
	}
	a->relayout_first = 0;
	a->relayout_again = false;
	a->sweeping = 0;
	a->settle_at = 0;
	a->active = false;
	a->pending = 0;
	a->inflight = 0;
	a->climbs = 0;
	a->reveals = 0;
	a->settling = 0;
}

void vitrin_a11y_frame_drawn(struct vitrin_shim *s, bool changed) {
	if (changed) {
		undescribe(s);
		note_free(s);
	} else if (s->a11y.described) {
		/* A new buffer all the same, so the core needs the mark with it. */
		vitrin_upstream_set_described(s, true);
	}
	relayout_arm(s);
}

void vitrin_a11y_frame_relayed(struct vitrin_shim *s) {
	s->a11y.freed = true;
	if (s->a11y.free_at == 0) {
		s->a11y.free_at = now_ms();
	}
}

void vitrin_a11y_frame_committed(struct vitrin_shim *s) {
	struct vitrin_a11y *a = &s->a11y;
	if (a->settling == 0) {
		return;
	}
	for (size_t i = 0; i < a->cap; i++) {
		struct vitrin_a11y_node *n = a->slots[i];
		if (n != NULL && n != TOMB && n->settle) {
			n->settle = false;
			a->settles++;
			issue(s, n->bus, n->path, R_STATES);
			/* Its place is layout's too. A node whose interfaces are
			 * still being read asks for its extents when they arrive. */
			if ((n->have & HAVE_EXTENTS) && n->component) {
				issue(s, n->bus, n->path, R_EXTENTS);
			}
		}
	}
	a->settling = 0;
}
