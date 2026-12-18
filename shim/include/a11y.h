// SPDX-License-Identifier: MPL-2.0
/*
 * a11y.h -- the in-shim AT-SPI2 collector (P2.1.4, issue #326).
 *
 * WHAT IT IS. The producer half of E2.1's normalization split: it walks the
 * app's accessible tree over the shim's private bus (a11y_bus.h) and keeps a
 * LIVE MIRROR of it, keyed by AT-SPI accessible path -- the pair (bus name,
 * object path) -- that P2.1.5 normalizes and pushes. Nothing in this file
 * crosses the TCB boundary: no AT-SPI vocabulary and no D-Bus type reaches
 * the core from here.
 *
 * PUSH, NOT POLL (PRD Doc 2 §6.2, Newton's model). The mirror is maintained
 * from the bus's own signals -- object:children-changed, state-changed,
 * text-changed and property-change -- and nothing here ever round-trips the
 * bus because an agent observed. The bus is called only to walk (a root at
 * surface map, a subtree a children-changed added) and to re-read ONE field
 * whose signal did not fit the mirror (a "refetch"). An agent's latency is
 * therefore never a function of D-Bus round trips.
 *
 * WHY A SIGNAL CAN BE APPLIED WITHOUT A LOCK-STEP WITH THE WALK. A signal is
 * applied only to a field the mirror already holds; a field whose read is
 * still in flight ignores it. The daemon delivers one sender's messages in
 * the order the sender sent them, so either the app answered the read
 * before the change (the reply arrives first, and the signal then applies on
 * top of it) or after it (the signal arrives first and is ignored, and the
 * reply already carries the change). Either order converges.
 *
 * WHAT NO SIGNAL CARRIES, measured against GTK 3 + at-spi2-atk by the
 * convergence test (tests/a11y_converge.py), and what the collector does:
 *
 *   - A node added to a window that is already mapped is mapped at the
 *     app's next layout, and the bridge sends no state-changed:showing for
 *     it -- SHOWING is computed when read. A read issued on children-changed
 *     can be answered before that layout. So every node adopted since the
 *     last frame owes ONE state re-read when the app next commits a frame
 *     (vitrin_a11y_frame_committed): the commit is the app's own statement
 *     that layout is done. Bounded (one read per new node), and triggered
 *     by the app, never by an observer -- still push.
 *   - ATK does not notify an object's FIRST name or description
 *     (atk_object_set_name/_description, GNOME bug 665870), so the bridge
 *     sends no property-change for it.
 *   - GTK 3's gtk_box_pack_start parents a child without emitting the
 *     container's "add" signal, which is what GtkContainerAccessible turns
 *     into children-changed:add, so the child is never announced.
 *
 * The last two are silent at the source, and no push model sees them: the
 * mirror holds the value it last read until another change to the same
 * node or its parent causes a re-read. Only a periodic re-walk would catch
 * them, and that is polling. They are recorded here for P2.1.9's coverage
 * matrix, which measures real apps, and the fixture sidesteps both on
 * purpose (tests/a11y_fixture.c says how).
 *
 * COALESCING (D-019's argument, applied to the bus). Every change marks the
 * mirror dirty; the mirror is pushed at most ONCE per dispatch round of the
 * bus -- the point at which vitrin_a11y_bus_pump has drained everything the
 * socket held -- and never while a read is outstanding, so a half-walked
 * tree is never pushed. A storm of a thousand signals in one round is one
 * push. A push normalizes the mirror (a11y_norm.h, P2.1.5) and stages it
 * as `push_tree` for the next commit the shim sends (upstream.h); when
 * asked for, it also writes a dump.
 *
 * THE DUMP (`--a11y-mirror PATH`, or VITRIN_SHIM_A11Y_MIRROR on the same
 * terms as the globals ledger's environment fallback in main.c): a
 * diagnostic, off by default, written atomically at each push. Its format
 * is the convergence test's comparison format and is documented at
 * write_dump in a11y.c; shim/tests/a11y_walk.py produces the same format
 * from a fresh walk with an independent client.
 */
#ifndef VITRIN_A11Y_H
#define VITRIN_A11Y_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct vitrin_shim;
struct vitrin_a11y_node; /* a11y.c */

/* An app controls everything it puts on its bus, so the mirror is bounded:
 * nodes past this many are not walked (and the refusal is logged once). */
#define VITRIN_A11Y_MAX_NODES 65536
/* A name, description or text longer than this is cut at a character
 * boundary (logged once). */
#define VITRIN_A11Y_MAX_STRING (1u << 20)

struct vitrin_a11y {
	bool active;   /* the four signal matches are installed */
	bool mapped;   /* a toplevel has mapped: the walk trigger (#326) */
	const char *dump_path;

	/* The mirror: an open-addressed hash of nodes, keyed by (bus, path). */
	struct vitrin_a11y_node **slots;
	size_t cap, len, tombs;

	bool dirty;     /* changed since the last push */
	unsigned pending; /* reads issued and not yet answered */
	bool cap_logged, trunc_logged, tree_cut_logged;

	/* Counters, all in the dump's header line. */
	uint64_t gen;       /* changes applied to the mirror, from any source */
	uint64_t signals;   /* signals of the four classes received */
	uint64_t applied;   /* ... applied to the mirror from their payload */
	uint64_t ignored;   /* ... for a node or field the mirror did not hold yet */
	uint64_t refetches; /* single-field re-reads a non-fitting signal caused */
	uint64_t settles;   /* post-frame state re-reads of newly adopted nodes */
	size_t settling;    /* nodes that still owe one */
	uint64_t walks;     /* root walks started: one per root per embed */
	uint64_t pushes;    /* coalesced pushes */
	uint64_t trees;     /* ... normalized and staged as push_tree (P2.1.5) */
	uint64_t errors;    /* reads the app answered with an error */
};

/* Install the four signal matches on the private bus. Runs right after the
 * bus is up, before the app exists. A shim without a bus collects nothing
 * and still runs: returns true then too; false only on a failure worth
 * failing bring-up for. */
bool vitrin_a11y_init(struct vitrin_shim *s);

/* The registry recorded an Embed (a11y_bus.c). Walked now if a surface has
 * mapped, else at the first map. */
void vitrin_a11y_root_embedded(struct vitrin_shim *s, const char *bus, const char *path);

/* An embedded root left, by Unembed or by its connection closing. */
void vitrin_a11y_root_removed(struct vitrin_shim *s);

/* A toplevel mapped (xdg.c). The first call walks every embedded root. */
void vitrin_a11y_surface_mapped(struct vitrin_shim *s);

/* The app committed a frame on a toplevel (xdg.c): issue the one state
 * re-read every node adopted since the last frame owes. */
void vitrin_a11y_frame_committed(struct vitrin_shim *s);

/* The end of one dispatch round of the bus (vitrin_a11y_bus_pump): the
 * coalescing point. */
void vitrin_a11y_round_end(struct vitrin_shim *s);

/* Free the mirror. Runs after the bus connection is gone. Idempotent. */
void vitrin_a11y_finish(struct vitrin_shim *s);

#endif /* VITRIN_A11Y_H */
