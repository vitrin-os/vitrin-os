/* semantic.h -- the app-facing native tree extension, served (P2.5.2).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * ====================================================================
 * WHAT THIS IS
 * ====================================================================
 *
 * `vitrin_semantic_manager_v1` is the global through which an app that builds
 * its own semantic tree hands it to this shim, beside its buffer, instead of
 * leaving the description to its accessibility stack
 * (protocol/vitrin-semantic-v1.xml, docs/protocol/15-vitrin-semantic-v1.md).
 * This file serves it and relays the tree to the core as
 * `vitrin_shim_surface.push_tree`, in the same bytes.
 *
 *   app  -> shim   vitrin_semantic_surface_v1.set_tree(fd, size, format)
 *   app  -> shim   wl_surface.commit
 *   shim -> core   attach, damage, push_tree(fd, size, version, format), commit
 *
 * Since version 2 it also puts the core's question about rows to the app, and
 * carries the answer back (P2.5.7, ROWS THE APP HAS NOT DRAWN):
 *
 *   core -> shim   request_rows(serial, source_key, first, count)
 *   shim -> app    rows_requested(serial, container, first, count)
 *   app  -> shim   set_rows(serial, fd, size, format)
 *   shim -> core   push_rows(serial, fd, size, format), or decline_rows(serial)
 *
 * ====================================================================
 * TWO PRODUCERS, ONE ENCODING: THE SHIM RELAYS, IT DOES NOT TRANSLATE
 * ====================================================================
 *
 * The accessibility bridge (a11y.c) NORMALIZES: it reads AT-SPI2 and writes
 * `canonical_v1`. This path RELAYS: the app already wrote `canonical_v1`, and
 * the format is canonical, so one tree has one encoding and the shim passes
 * the app's bytes up unchanged. That is what makes "one node model from two
 * producers" a byte comparison rather than a claim (plan C6), and it is why
 * nothing here parses a tree into a structure: the bytes are checked in
 * place, copied once, and relayed.
 *
 * Unchanged bytes are only right because the reference layout makes the
 * app's coordinate space the upstream one (xdg.c: one maximized toplevel at
 * the view's origin, placed by its window geometry, scale 1). The protocol
 * page says so, and says that a shim with any other layout re-encodes.
 *
 * ====================================================================
 * THE CHECKS ARE THE CORE'S READER, HELD AT THE APP'S DOOR
 * ====================================================================
 *
 * `vitrin_semantic_check_payload` holds a payload to every rule the core's
 * reader holds a full tree to (crates/vitrin-protocol/src/tree.rs,
 * `Tree::decode`), plus the three set_tree adds because a relay of
 * unchanged bytes has to keep them itself: only the properties name,
 * description, value and source_key, and from version 2 the four that
 * describe a list; no duplicate source_key; no state `synthetic`. A payload
 * that fails is the Wayland protocol error
 * `invalid_tree` on the app's connection, and none of it goes upstream.
 *
 * WHY HERE AND NOT ONLY IN THE CORE. The core reads every payload anyway, and
 * a payload it cannot read closes the SHIM's connection (`invalid_tree`,
 * log-and-close). Relaying an app's bad tree unchecked would let an app close
 * its own realm's link to the core and leave the core's log blaming the shim.
 * Checking here keeps the core's `invalid_tree` a statement about a broken
 * shim, and makes the app's mistake an error on the request that caused it.
 *
 * WITHOUT RECURSION, AND WITHOUT A PARSE. Every walk below is a loop over the
 * payload or over arrays sized by its node count; the reachability walk keeps
 * its own stack. A deep tree costs memory proportional to its node count,
 * which the 65536-node bound caps, and never stack.
 *
 * ====================================================================
 * WHICH TREE GOES UP
 * ====================================================================
 *
 * The front toplevel's (xdg.c `front_toplevel`: the most recently mapped
 * toplevel still mapped, which under the reference layout is the one on
 * screen). While its surface has a `vitrin_semantic_surface_v1`, or has just
 * destroyed one and not committed since, this file owns the upstream tree:
 * the bridge's trees are dropped at `vitrin_upstream_stage_tree`, never mixed
 * in (`vitrin_semantic_owns_tree`).
 *
 * The empty tree goes up whenever the core would otherwise hold a native tree
 * that no longer describes the pixels on screen: at the commit that follows a
 * destroy (page 15's destroy), when a toplevel with no native tree comes to
 * the front, and while the front surface has the object but has set no tree
 * yet. After the first two the bridge's next tree goes up as it does for an
 * app that never bound the global; the shim does not re-push one for it, so
 * the core holds the empty tree until the bridge's mirror next changes.
 *
 * At most one relay per commit, and none for a tree byte-identical to the one
 * this file staged last, provided nothing else has staged one since. An app
 * may set its tree every frame -- egui rebuilds its AccessKit tree every frame
 * -- and costs the core nothing when it did not change.
 *
 * DESCRIBED WITH EVERY COMMIT. While this file owns the upstream tree, every
 * commit the shim sends carries `mark_described` (upstream.c): the app sets
 * its tree with the commit that draws what it describes, and a commit with no
 * new tree is the app saying the current one still holds (page 15).
 *
 * DOUBLE-BUFFERED BY wlroots, NOT BY HAND. The pending and current trees are
 * a `wlr_surface_synced`, so a tree set on a surface whose commit is cached
 * (a synchronized subsurface, a commit held by a lock) becomes current with
 * exactly the state it was committed with. Only an xdg_toplevel's tree is
 * ever relayed (version 1's rule), but the state stays right on every
 * surface.
 *
 * ====================================================================
 * ROWS THE APP HAS NOT DRAWN (P2.5.7)
 * ====================================================================
 *
 * The core asks for rows of a container by the key the app gave it. The shim
 * puts that to the app whose tree the core holds, the front toplevel's, and
 * owes the core one answer for each ask: the app's bytes, held first to the
 * rules the core holds them to, or decline_rows.
 *
 * IT DECLINES when there is nobody to ask: no native tree in front (the
 * bridge's tree has no app behind it that could answer), an object of version
 * 1, or MAX_OPEN_ASKS of the app's answers still to come. It declines for the
 * app when the object, its surface or its place in front goes away with asks
 * open, and when the app answers with the empty tree.
 *
 * IT SETS NO TIME OF ITS OWN. An app that never answers costs the shim one
 * table entry, and the core stops waiting by itself.
 *
 * AN ANSWER IS NOT SURFACE STATE. No commit applies it, it is no tree of any
 * surface, and it goes up the moment it has passed.
 */
#ifndef VITRIN_SEMANTIC_H
#define VITRIN_SEMANTIC_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <wayland-server-core.h>

#include "a11y_norm.h" /* VITRIN_TREE_MAX_SOURCE_KEY */

struct semantic_surface;
struct vitrin_shim;
struct wlr_surface;

/* What a payload check found. VITRIN_SEMANTIC_OK, or the one rule a payload
 * broke first -- reported in the shim's log and the protocol error's
 * message, never on the wire as a code of its own: the app gets
 * `invalid_tree` for all of them. */
enum vitrin_semantic_check {
	VITRIN_SEMANTIC_OK = 0,
	VITRIN_SEMANTIC_TOO_LARGE,      /* over 16 MiB */
	VITRIN_SEMANTIC_TRUNCATED,      /* a field runs past the end */
	VITRIN_SEMANTIC_BAD_MAGIC,      /* not `VTRE` */
	VITRIN_SEMANTIC_BAD_FORMAT,     /* the header's format is not canonical_v1 */
	VITRIN_SEMANTIC_TOO_MANY_NODES, /* over 65536 */
	VITRIN_SEMANTIC_ID_ORDER,       /* an id that is zero or not ascending */
	VITRIN_SEMANTIC_LENGTH,         /* a record_len that is not the record */
	VITRIN_SEMANTIC_TRAILING,       /* bytes after the last record */
	VITRIN_SEMANTIC_BAD_ROLE,       /* not a node_role entry */
	VITRIN_SEMANTIC_RECORD_FLAGS,   /* a flag bit other than bounds, or bounds without it */
	VITRIN_SEMANTIC_BAD_STATES,     /* over 64, not ascending, or not node_state entries */
	VITRIN_SEMANTIC_SYNTHETIC,      /* the state `synthetic` (set_tree's rule 3) */
	VITRIN_SEMANTIC_BAD_PROPERTIES, /* over 64, not ascending, or a value outside its rule */
	VITRIN_SEMANTIC_PROPERTY,       /* not one the object's version lets an app set (rule 1) */
	VITRIN_SEMANTIC_DUPLICATE_KEY,  /* two records with one source_key (rule 2) */
	VITRIN_SEMANTIC_ROOT,           /* root not a record, or a child, or nonzero when empty */
	VITRIN_SEMANTIC_DANGLING,       /* a child id that is no record */
	VITRIN_SEMANTIC_PARENTAGE,      /* a node with two parents, or none */
	VITRIN_SEMANTIC_UNREACHABLE,    /* a cycle cut off from the root */
	VITRIN_SEMANTIC_NO_MEMORY,      /* the check could not allocate; refused, never passed */
	/* A set_rows whose payload is a tree, but not the rows asked for: */
	VITRIN_SEMANTIC_ROWS_CONTAINER, /* its root is not the container asked about */
	VITRIN_SEMANTIC_ROWS_BOUNDS,    /* a node has bounds: a row that is drawn */
	VITRIN_SEMANTIC_ROWS_TOO_MANY,  /* more rows than `count` */
	VITRIN_SEMANTIC_ROWS_ROLE,      /* a child of the root whose role is not a row's */
	VITRIN_SEMANTIC_ROWS_POSITION,  /* a row that is not the one its place calls for */
};

/* The rows one ask is about: `count` of them from `first` on, under the
 * container with this source_key. */
struct vitrin_rows_range {
	uint8_t key[VITRIN_TREE_MAX_SOURCE_KEY];
	uint32_t key_len;
	uint32_t first, count;
};

/* The check's name for a result, for logs and the protocol error's text. */
const char *vitrin_semantic_check_name(enum vitrin_semantic_check c);

/* Hold `len` bytes at `p` to every full-tree rule and set_tree's three, as
 * `version` of the interface states them. Pure: reads only `p`, allocates
 * scratch of O(node count) and frees it. `nodes`, if not NULL, receives the
 * header's node count on success. */
enum vitrin_semantic_check vitrin_semantic_check_payload(const uint8_t *p, size_t len,
	uint32_t version, uint32_t *nodes);

/* The same, and then set_rows's rules: the rows `asked` names, none of them
 * drawn, or the empty tree (`*nodes` 0). */
enum vitrin_semantic_check vitrin_semantic_check_rows(const uint8_t *p, size_t len,
	uint32_t version, const struct vitrin_rows_range *asked, uint32_t *nodes);

/* FNV-1a, 64-bit: the digest the ledger records for a tree and
 * tests/mock_core.c traces for every push_tree, so a test can say that the
 * bytes the core read are the bytes the app wrote. */
uint64_t vitrin_semantic_digest(const uint8_t *p, size_t len);

struct vitrin_semantic {
	struct vitrin_shim *shim;
	struct wl_global *global; /* NULL when it could not be created */

	/* The tree this file staged last, for the unchanged-tree rule. Valid only
	 * while `last_stage` equals the upstream's staging count, which is what
	 * makes a bridge tree staged in between (before this file owned the
	 * surface, or after) invalidate it. */
	uint8_t *last;
	uint32_t last_len;
	uint64_t last_stage;
	bool have_last;
	/* The upstream tree is this file's: the front toplevel's surface
	 * describes itself. Cleared when that stops, by the empty tree's relay. */
	bool owned;
	/* The one surface with asks the core still waits for: only the front one
	 * is asked, and one that leaves the front has its asks declined. */
	struct semantic_surface *asked;
	/* Whose tree was staged last, and whose the core has: the one the last
	 * commit carried. The core asks by the tree it has. NULL for a tree that
	 * is no surface's (the empty one, or the bridge's). */
	struct semantic_surface *staged, *served;
};

/* Advertise `vitrin_semantic_manager_v1` (globals.c). A failure is logged and
 * the shim runs without it: an app that needs it finds no such global and
 * says so, which is the same as a shim that predates it. */
void vitrin_semantic_create(struct vitrin_shim *s);

/* After `wl_display_destroy`: free what the file holds. Per-surface records
 * are freed with their surfaces, inside `wl_display_destroy_clients`. */
void vitrin_semantic_finish(struct vitrin_shim *s);

/* True while the front toplevel's surface has a `vitrin_semantic_surface_v1`,
 * or destroyed one and has not committed since: the upstream tree is this
 * file's, and the accessibility bridge's must not be staged
 * (upstream.c `vitrin_upstream_stage_tree`). */
bool vitrin_semantic_owns_tree(const struct vitrin_shim *s);

/* The front toplevel may have changed (xdg.c, on focus and on unmap). Relay
 * the new front's current tree if it has one, and the empty tree if the tree
 * upstream is a native one that no longer describes the front (WHICH TREE
 * GOES UP). Idempotent: called again with nothing changed, it relays nothing
 * new. */
void vitrin_semantic_front_changed(struct vitrin_shim *s);

/* A commit took the staged tree to the core (upstream.c). `native` says that
 * it was this file's. */
void vitrin_semantic_tree_sent(struct vitrin_shim *s, bool native);

/* The core's request_rows (upstream.c). Asks the front toplevel's app, or
 * declines at once. Either way the core gets exactly one answer to `serial`,
 * unless the app never gives one. */
void vitrin_semantic_request_rows(struct vitrin_shim *s, uint32_t serial,
	const struct vitrin_rows_range *range);

#endif /* VITRIN_SEMANTIC_H */
