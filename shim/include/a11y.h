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
 * text-changed, property-change and bounds-changed -- and nothing here ever
 * round-trips the bus because an agent observed. The bus is called only to
 * walk (a root at
 * surface map, a subtree a children-changed added), to re-read ONE field
 * whose signal did not fit the mirror (a "refetch"), to climb from a
 * node the app signalled but never announced (UNANNOUNCED CHILDREN, below),
 * and to re-read a child list a signal says may have lost a child without
 * a word (SILENT REMOVALS, below).
 * An agent's latency is therefore never a function of D-Bus round trips.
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
 *   - Disabled and hidden are each read from the ABSENCE of states
 *     (a11y_norm.c: neither enabled nor sensitive; not visible), and a
 *     bridge may signal only one of a pair. Measured 2026-12-19 against
 *     Firefox ESR on the epoch/CAS gate's page: a button disabled from
 *     script never read disabled, because the bit the collector flipped
 *     left its partner set, so an act on it was judged against a button
 *     the core thought enabled. A state-changed for enabled, sensitive,
 *     showing or visible therefore re-reads the node's whole state set
 *     (a refetch) instead of flipping the one bit it names.
 *
 *   - A node added to a window that is already mapped is mapped at the
 *     app's next layout, and the bridge sends no state-changed:showing for
 *     it -- SHOWING is computed when read. A read issued on children-changed
 *     can be answered before that layout. So every node adopted since the
 *     last frame owes ONE state re-read when the app next commits a frame
 *     (vitrin_a11y_frame_committed): the commit is the app's own statement
 *     that layout is done. A node with extents re-reads them then too. Bounded (one read per new node), and triggered
 *     by the app, never by an observer -- still push.
 *   - ATK does not notify an object's FIRST name or description
 *     (atk_object_set_name/_description, GNOME bug 665870), so the bridge
 *     sends no property-change for it.
 *   - GTK 3's gtk_box_pack_start parents a child without emitting the
 *     container's "add" signal, which is what GtkContainerAccessible turns
 *     into children-changed:add, so the child is not announced. Nor is its
 *     removal, unless another child was added through "add" since:
 *     GtkContainerAccessible announces a removal only for a child in the
 *     list it re-reads at an "add".
 *
 * BOUNDS (P2.1.9's prerequisite). A node that implements Component has its
 * extents read with GetExtents in window coordinates (a11y_norm.h says why
 * those are the surface's buffer coordinates here). Three triggers re-read
 * them, all the app's: bounds-changed, whose own rectangle is never applied
 * because the bridge chooses its coordinates (at-spi2-atk reports the
 * screen's); the post-frame re-read below, since a node's place, like
 * its SHOWING state, is layout's; and the relayout sweep (MOVED WITHOUT A
 * WORD, below), for a node that was already in place and moved.
 *
 * MOVED WITHOUT A WORD. Firefox ESR 140.12 moves nodes and never says so:
 * measured 2026-12-19 with dbus-monitor on the private bus, on the identity
 * corpus (shim/tests/firefox/pages/identity-corpus.html) and on a page that
 * scrolls itself, it sent no bounds-changed at all -- not when the page
 * scrolled, not when a sibling inserted above a node pushed it down, not
 * when a neighbour's text grew and pushed it right -- while a fresh walk
 * read every moved node's new place. The mirror kept the old one: after
 * three scrolls, all 60 of the page's buttons sat where they had been before
 * the first. A node's place is the one field every agent acts on (a click
 * aims at it, and a node: grant's redaction and click clipping are cut from
 * it), so a stale one is not a stale label: it sends a click, or a grant's
 * window, to whatever now sits there. So every frame the shim composes with
 * new pixels from the app, from any of its surfaces
 * (vitrin_a11y_frame_drawn), (re)starts a timer, and VITRIN_A11Y_RELAYOUT_MS
 * after the app's last frame -- but never more than
 * VITRIN_A11Y_RELAYOUT_MAX_MS after the first frame it waits for, so an app
 * that animates without pause is still swept -- every node whose extents the
 * mirror holds re-reads them once: the RELAYOUT SWEEP. Its reads are quiet
 * (SILENT REMOVALS, below), so a push never waits for one; a read that finds
 * the node where it was changes nothing and costs no push. One sweep is on
 * the bus at a time; a frame committed while one is there owes exactly one
 * more, once it ends, because some of its answers may predate that frame.
 * Triggered by the app's own frames, never by an observer, and bounded: one
 * GetExtents per node with Component per settled burst of frames, at most
 * one sweep per VITRIN_A11Y_RELAYOUT_MAX_MS. What stays: the tree pushed
 * between the change and the sweep -- a DOM change's own signals are applied
 * and can be pushed before the frame that lays it out -- carries the old
 * place for up to VITRIN_A11Y_RELAYOUT_MS after the app's last frame, plus
 * one sweep's round trips.
 *
 * IN TRANSITION (P2.3.4). A node is in transition -- `in_transition` in the
 * pushed tree (12-semantic-nodes.md), mid-animation and with bounds that are
 * not final -- from the relayout sweep that finds it moved until
 * VITRIN_A11Y_SETTLE_READS sweeps in a row find it where it was. AT-SPI has
 * no animation state and Firefox sends nothing while a node moves (above),
 * so motion between two reads is the one evidence there is, and stillness
 * across reads the one evidence it ended. One still read is not enough:
 * measured 2026-12-19 on the transition gate's page
 * (shim/tests/firefox/pages/in-transition.html, a 1.2 s slide), a rule that
 * cleared the mark on one quiet read cleared it mid-slide in 11 of 100
 * slides, and in one of them the act the core then performed landed off the
 * button. Software-rendered Firefox stalls for longer than
 * VITRIN_A11Y_RELAYOUT_MS mid-animation, and two reads inside one stall
 * agree. A still read counts only if the app was free to draw at some moment
 * since the sweep before it: if the shim answered a wl_surface.frame callback
 * of its since then, or holds none. An animation steps at its frame callbacks,
 * so while the shim holds one the node stands still for that reason alone.
 * Measured 2026-12-29 with six realms to a CPU: the core answered so late that
 * both reads fell inside one hold at almost every step of the slide, the mark
 * was off for most of it, and acts landed off the button. Counted this way, two
 * still reads have a whole frame of the app's between them, however slow the
 * machine. So that no mark outlives its motion either, a sweep that ends with
 * any node in transition owes one more VITRIN_A11Y_RELAYOUT_MS later,
 * whether or not the app draws again and however many frames it draws
 * meanwhile (the settle clock): while a node moves the marked tree follows
 * it every VITRIN_A11Y_RELAYOUT_MS plus one sweep's round trips, and a node
 * that stopped is cleared about VITRIN_A11Y_SETTLE_READS such intervals
 * later. A node that jumped once (a scroll, a reflow) is marked for that
 * long too: a jump is a move the collector cannot tell from the first step
 * of an animation. What it cannot see: a node that started moving after the
 * last sweep, until the next one (at most VITRIN_A11Y_RELAYOUT_MAX_MS while
 * frames come). The core, not this file, says what an actuation aimed at a
 * node in transition gets.
 *
 * STATES OF WHAT MOVED. A place can decide a state. Qt 6.12's item views work
 * out whether a row is visible when they are asked, from where it is, and send
 * nothing when that changes (qtbase, src/widgets/accessible/itemviews.cpp):
 * measured 2026-12-29 on a QListWidget of 500 rows, each row a scroll brought
 * into view stayed hidden in the mirror, and one that left it would have stayed
 * visible. So a node found somewhere else is asked for its states again, and
 * once more when it has settled, because the first answer may be of a place it
 * only passed. Quiet, and only for a node that was on the shim's output or is
 * now: a list has all of its rows move at each turn of the wheel, and what is
 * asked for is bounded by what the screen holds and not by the rows.
 *
 * DESCRIBED (GHSA-mfwp-6fhv-hw52). The core cuts a node: grant's capture from
 * the tree's bounds, so it has to know whether they fit the pixels it holds,
 * and by MOVED WITHOUT A WORD they do not between a frame that moved a node
 * and the sweep that finds it. The tree is taken to describe the last frame
 * only once a relayout sweep has said so: one that began at least
 * VITRIN_A11Y_RELAYOUT_MS after the app was free to draw, was not overtaken by
 * another frame, and found every node where the mirror has it, with none in
 * transition. FREE TO DRAW is counted from the last frame or the last move
 * found, whichever is later: at once if the shim holds no wl_surface.frame
 * callback of the app's, else when it next answers one. While the shim holds
 * one, stillness is the shim's own doing: an app may lay a move out and answer
 * GetExtents for it, and draws it only at its callback, which comes with the
 * core's frame_done. Measured 2026-12-28 on Firefox with a busy core, that is
 * over 400 ms, longer than the still sweeps take. The shim
 * then sends `mark_described` (upstream.h), on a commit of its own if the app
 * draws nothing. Every frame that changes a pixel ends it, and so does a
 * pushed tree whose nodes are not the same ones in the same places; such a
 * push starts a sweep's clock itself, because no frame need follow it. A push
 * that changes only words or states does not end it. So a frame is described about
 * VITRIN_A11Y_RELAYOUT_MS plus one sweep after it was drawn, a jump
 * VITRIN_A11Y_SETTLE_READS sweeps later still, and an app that never stops
 * drawing is never described. The core keeps what the last mark said for every
 * pixel no frame has drawn on since, until a pushed tree moves a node, so
 * between marks it is the damage upstream.c sends that a node: grant is cut
 * by. What this cannot see: an app that has laid a move out, answers for it,
 * is free to draw it, and does so later than those still sweeps take.
 *
 * LATE RE-READ. Every adopted node also owes one more re-read of its states,
 * extents and text VITRIN_A11Y_LATE_MS after the app first answered for it,
 * on a timer: bounded (one per new node), started by the adoption the app
 * caused, never by an observer. The post-frame re-read is not enough for
 * Firefox, which answers it too early or never: measured 2026-12-18 on ESR
 * 140.12 with the semantic gate's page
 * (shim/tests/firefox/pages/semantic-gate.html), Firefox answered GetExtents
 * for every node of the page with -1,-1,-1,-1 and left SHOWING clear the
 * first time it was asked, held the real values a moment later (a fresh walk
 * read the button "Charlie" at 520,125 160x96), and sent no signal and
 * committed no frame in between: the mirror kept -1 with settles=0. That
 * fits Firefox computing its accessibility cache's bounds only once a client
 * has asked for them (its pref accessibility.enable_all_cache_domains
 * computes them all from the start), so the late re-read asks again after
 * the first answer, not after adoption. The text joined it on 2026-12-19: in
 * one realm boot in three of the delta-size session's article page
 * (browse-article.html), Firefox answered GetText with "" for four nodes --
 * three toolbar buttons and the page's marker paragraph, whose names it
 * answered right -- and never sent text-changed for them, so the mirror kept
 * "" for as long as the session ran. A value that changes later without a
 * signal stays stale, as below.
 *
 * UNANNOUNCED CHILDREN. A child no children-changed announced does not stay
 * unseen: once shown it sends signals of its own (state-changed,
 * property-change, ...), and those name a node the mirror does not hold.
 * Such a signal starts a CLIMB: the collector asks that node for its Parent,
 * and an unknown parent for its own, until it reaches a node the mirror
 * holds, and re-reads that node whole -- every field and its child list, so
 * the new child, and whatever else changed under it unannounced, is walked.
 * The app's signal triggers it, never an observer: still push. Bounded:
 * VITRIN_A11Y_MAX_CLIMBS at once, no deeper than the mirror's depth bound,
 * one re-read of a node at a time. Measured 2026-12-18 on two unmodified
 * apps, it is how their trees are seen at all. Firefox ESR 140.12 builds its
 * chrome after the walk has read the frame with no children, and announces
 * none of it on the frame: the mirror held 2 of a fresh walk's 75 nodes, and
 * holds all 75 with the climb. GTK 4 (4.24) lists a window under its root
 * only once its Embed is answered, and says nothing when it starts to;
 * a11y_bus.c answers the Embed before the walk's first read for that reason.
 *
 * SILENT REMOVALS. Firefox ESR 140.12's chrome drops nodes and never sends
 * children-changed:remove for them; the content process's removals are
 * announced. dbus-monitor on the private bus, 2026-12-18, three runs on two
 * pages: every chrome removal was one of three shapes, and each leaves a
 * trace the collector now follows:
 *
 *   - REPLACED AT ITS INDEX: children-changed:add names the new child at
 *     the old one's index and nothing names the old one (the toolbar's
 *     Stop and Reload buttons). So an applied add also owes one re-read of
 *     the parent's child list.
 *   - AN EMBEDDED CHILD LEAVES A HYPERTEXT: text-changed:delete of one
 *     U+FFFC on the parent, no children-changed (the urlbar box's empty
 *     button). So a text-changed whose run holds U+FFFC, either way, owes
 *     the same re-read: that character stands for an embedded child.
 *   - UNDER A SIBLING, IN THE SAME CHANGE: no signal at all, on the node,
 *     its parent or its siblings (the "Not Secure" label under "View site
 *     information", which left with the urlbar box's button; the image
 *     beside it lost its description "Connection is not secure" the same
 *     way). So a re-read that finds a child gone that no removal announced
 *     -- a SILENT DROP, counted -- also re-reads, once, each remaining
 *     child's states, name and description, and the child list of each
 *     that has children: the change that dropped one without a word is the
 *     kind that changes its siblings without a word too.
 *
 * Each such re-read is QUIET: one call, `pending` does not count it, so a
 * push never waits for one -- the mirror it corrects is whole. (Measured:
 * counted, a child-list re-read sent just before Firefox went busy at
 * start-up held back its first full push by up to 7 s, long enough for the
 * coverage matrix to take a 2-node tree as settled.) The reads its reply
 * starts, for a child it newly lists, are counted as at any walk. No
 * child-list re-read is sent while one for the same node is on its way (the
 * ordering argument above makes that safe). Each is triggered by the app's
 * own signal, or by a drop its signal led to: still push, and bounded by
 * what the app does. Before this, the mirror kept 13 such nodes in each of
 * 8 runs on solid.html and 3 to 5 in the coverage matrix's, so its Firefox
 * column moved from run to run; with it, the mirror's nodes equal a fresh
 * walk's on both pages (tests/a11y_silent.py replays the three shapes).
 *
 * FOCUS LEFT WITHOUT A WORD. Firefox ESR 140.12 says which node the focus came
 * to and never which one it left: measured 2026-12-29 on the coverage matrix's
 * page, five clicks from field to field sent one state-changed:focused each,
 * with detail1 1, and none with 0. The page and every field once clicked
 * stayed focused in the mirror, and the core types into a node (type_into)
 * only while it is the tree's one focused node, so it never did in a Firefox
 * page. So when a node has gained focus, by a signal or by a read of its states
 * (a field that is added with the focus in it), and the mirror holds more than
 * one focused at the end of the round, each of them is asked for its states
 * again. It asks and does not clear: whether an app has one focus or one a
 * window is the app's to say. Quiet: until the answers are in, the core's tree
 * has both focused, and the core types into neither. With the push held back
 * it would have the old one alone, and a text for that would land in the new
 * one. A gain while those reads are out is looked at once all of them have
 * come back, so there is one a node at most.
 *
 * What stays silent at the source, and no push model sees: a first name or
 * description (ATK, above); a removal no signal and no drop leads to --
 * GTK 3's packed child above, until its parent's next add or a climb; and
 * a state change no signal announces -- Firefox set ATSPI_STATE_OPAQUE on
 * five chrome nodes without one (every field still differing, in the two
 * runs examined node by node). The mirror holds what it last read until
 * another change to the same node or its parent causes a re-read. Only a
 * periodic re-walk would catch them, and that is polling. They are
 * recorded here for P2.1.8's coverage matrix (#330), which measures real
 * apps, and the fixture sidesteps them on purpose (tests/a11y_fixture.c
 * and tests/a11y_converge.py say how).
 *
 * TEXT IN THE CHILDREN. The text of an element may be what its children say.
 * When a page puts another text in one, Chromium 159 replaces the leaf that
 * holds it and says so with children-changed, and sends no text-changed for the
 * element: measured 2026-12-31 with dbus-monitor on the private bus. The mirror
 * then had a list's rows with the text they had before a scroll, each over a
 * child with the new one. So a node with a text whose children changed has it
 * read again. Not quiet, so that no tree is pushed with the two apart, and one
 * read at a time for a node, by the ordering argument above.
 *
 * TEXT PAST THE MIRROR (P2.2.9). A text over 4096 bytes is pushed whole, as
 * runs whose cuts each node keeps from push to push (a11y_runs.h). The mirror
 * holds at most VITRIN_A11Y_MAX_STRING bytes of it. Of a longer one it holds
 * the start and knows that it does, so the pushed text ends by saying that it
 * goes on, and an edit of it is never applied from its payload: what a
 * deletion brings within the bound is text the mirror never had. It is
 * re-read. An edit wholly past the bound changes nothing the mirror holds,
 * and so nothing the core sees.
 *
 * HOW MANY ROWS (P2.1.12). Many toolkits make accessibles only for the rows
 * they have drawn: of 10,000 rows GTK 4 gave 29, Firefox and Chromium 30, Qt's
 * QML 39. Nothing here can invent the rest, but the app often says how many
 * there are, and the push passes it on (a11y_norm.h). A node whose role is a
 * list's or a row's has its GetAttributes read, for `posinset`, `setsize` and
 * `child-item-count`, and a list with a Table its NRows. Only those roles,
 * and an alert's for `xml-roles` (a11y_norm.c, FIREFOX'S ALERT): read for every
 * node, it would be a call more for each. No signal tells of a change
 * to any of them, so the relayout sweep reads them again where they said
 * something before: scrolling or growing a list draws a frame. Of a web page's
 * list it reads one row for them all, and the others while there are more rows
 * than are drawn. The late re-read asks for them all once more: Firefox may
 * answer at first with its own count of the rows that are there, and with what
 * the page declares a moment later, and says nothing when that changes (measured
 * 2026-12-29: 20, then 500 within 330 ms). A page that draws nothing more would
 * keep the first answer otherwise. A browser's own count is as stale once a row
 * has gone, and would read as a page's word that one is missing, so it is cut to
 * the rows that remain until it is read again.
 *
 * What the shim leaves out itself is marked the same way. A child the app has
 * and the mirror does not -- past VITRIN_A11Y_MAX_NODES, below the depth bound,
 * not read yet, or in a very large list one the app would not name -- is counted
 * on its parent, and goes up as `children_omitted`, so a cut tree is not taken
 * for a whole one. When room comes free, the children that had none are read.
 *
 * A VERY LARGE LIST (P2.1.12). Not every toolkit gives only the rows it draws.
 * Qt's widgets return a child for every row, and one GetChildren of 1,000,000
 * took the app 9.8 s, in which it did nothing else. So a list is asked for its
 * ChildCount first. Up to VITRIN_A11Y_PART children are read in one call, as any
 * node's are. More are read by index, VITRIN_A11Y_ROWS_ASKED calls out at a
 * time, and what is there is pushed after each part of VITRIN_A11Y_PART, with
 * the rest marked as left out, until all are in or the mirror is full. When room
 * comes free, the reading goes on.
 *
 * The list may change while it is read. By the ordering argument above, when an
 * answer arrives the mirror has every change the app announced before it. So an
 * answer for index i is the next row exactly if the mirror holds i of them; any
 * other is dropped, and its index asked for again. A child added or removed past
 * what has been read only changes how many are left. A signal that does not fit,
 * or a ChildCount the mirror cannot account for, has the list read again from
 * the start. Its old nodes stay in the mirror until then, and no push happens
 * before it has been read as far as it was, so an agent never sees it shrink for
 * having been read again.
 *
 * COALESCING (D-019's argument, applied to the bus). Every change marks the
 * mirror dirty; the mirror is pushed at most ONCE per dispatch round of the
 * bus -- the point at which vitrin_a11y_bus_pump has drained everything the
 * socket held -- and never while a read is outstanding (a quiet re-read,
 * SILENT REMOVALS, does not count: it corrects a whole tree), so a
 * half-walked tree is never pushed. A storm of a thousand signals in one round is one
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
struct wl_event_source;
struct vitrin_a11y_node; /* a11y.c */
struct a11y_read;        /* a11y.c */

/* An app controls everything it puts on its bus, so the mirror is bounded:
 * nodes past this many are not walked, the refusal is logged once, and their
 * parents say so in the tree (HOW MANY ROWS). */
#ifndef VITRIN_A11Y_MAX_NODES /* smaller in a11y-list-rows's shim (meson.build) */
#define VITRIN_A11Y_MAX_NODES 65536
#endif
/* A name, description or text longer than this is cut at a character
 * boundary (logged once; TEXT PAST THE MIRROR). */
#define VITRIN_A11Y_MAX_STRING (1u << 20)
/* At most this many reads are on the bus at once; the rest wait in a FIFO,
 * and those for the rows of a very large list in one that goes before it.
 * The private daemon (a11y_bus.c) sets no <limit>, so it keeps dbus's
 * compiled-in max_replies_per_connection, 128 -- a bound on the untrusted
 * app as much as on the shim, so it stays -- and answers a call past it with
 * LimitsExceeded instead of delivering it. Adopting a child list costs six
 * reads a node, so a list of 22 asked for 132 at once and the excess came
 * back as errors, recorded as empty fields and empty child lists: measured
 * 2026-12-18 on an unmodified GTK 4 app of 60 nodes, whose mirror was
 * partial in 11 of 12 runs without this bound (and 0 of 24 with it). 64 is
 * half the bound, so the pacing does not hang on its edge. */
#define VITRIN_A11Y_MAX_INFLIGHT 64
/* At most this many ScrollTo calls (vitrin_a11y_reveal) wait for the app's
 * answer at once; a reveal past it is dropped. An agent paces those calls, so
 * without a bound of their own an app that never answers them would use up the
 * 128 replies above and starve the reads. They wait without a timeout: one that
 * gave up on its own side would free a place here and none at the daemon, which
 * holds a call until it is answered or the app is gone. Not sent NO_REPLY_EXPECTED instead:
 * at-spi2-atk answers such a call all the same (measured 2026-12-28 on GTK 3),
 * and the daemon then rejects, and logs, every answer. */
#define VITRIN_A11Y_MAX_REVEALS 8
/* A read the daemon refused (LimitsExceeded) is the bus's answer, not the
 * app's, so it is queued again rather than recorded as an empty field; at
 * most this many times, after which it counts as an error like any other. */
#define VITRIN_A11Y_MAX_RETRIES 8
/* At most this many climbs (UNANNOUNCED CHILDREN, above) at once; a signal
 * past it starts none, and the climbs under way usually end at the same
 * ancestor anyway. */
#define VITRIN_A11Y_MAX_CLIMBS 16
/* The late re-read's delay (LATE RE-READ, above), counted from the app's
 * first answer for a node. */
#define VITRIN_A11Y_LATE_MS 500
/* ... and the nodes due within this long of each other are re-read together.
 * The rows of a long list are first answered for one after another, and a push
 * for each few of them would send the core the whole tree every time. */
#define VITRIN_A11Y_LATE_BATCH_MS 50
/* The relayout sweep (MOVED WITHOUT A WORD, above): this long after the
 * app's last frame, and never more than VITRIN_A11Y_RELAYOUT_MAX_MS after the
 * first frame it waits for. */
#define VITRIN_A11Y_RELAYOUT_MS 100
#define VITRIN_A11Y_RELAYOUT_MAX_MS 500
/* IN TRANSITION, above: sweeps in a row, of those the app was free to draw
 * before, that must find a node in transition where it was before it is settled. */
#define VITRIN_A11Y_SETTLE_READS 2
/* A VERY LARGE LIST, above: a list of more children than this is read in parts
 * of as many. One GetChildren for them all keeps the app from anything else:
 * at the 9.8 us a row that Qt took, 40 ms for this many. */
#ifndef VITRIN_A11Y_PART /* likewise */
#define VITRIN_A11Y_PART 4096
#endif
/* ... and this many GetChildAtIndex calls of one list are out at once, a
 * quarter of what may be: the fields of the rows it has share the bus. */
#define VITRIN_A11Y_ROWS_ASKED 16

struct vitrin_a11y {
	bool active;   /* the five signal matches are installed */
	bool mapped;   /* a toplevel has mapped: the walk trigger (#326) */
	const char *dump_path;

	/* The mirror: an open-addressed hash of nodes, keyed by (bus, path). */
	struct vitrin_a11y_node **slots;
	size_t cap, len, tombs;

	bool dirty;     /* changed since the last push */
	unsigned pending;  /* reads queued or on the bus, not yet answered */
	unsigned inflight; /* ... of them on the bus: at most VITRIN_A11Y_MAX_INFLIGHT */
	struct a11y_queue {
		struct a11y_read *head, *tail; /* the rest, oldest first */
	} row_queue, queue; /* `row_queue` goes first: the rows of a very large list */
	bool cap_logged, trunc_logged, tree_cut_logged;
	bool parts_due; /* a very large list may have a part to read (A VERY LARGE LIST) */
	bool refused;   /* a child had no room: it gets its node once there is some */

	/* Counters, all in the dump's header line. */
	uint64_t gen;       /* changes applied to the mirror, from any source */
	uint64_t signals;   /* signals of the five classes received */
	uint64_t applied;   /* ... applied to the mirror from their payload */
	uint64_t ignored;   /* ... for a node or field the mirror did not hold yet */
	uint64_t refetches; /* single-field re-reads a non-fitting signal caused */
	uint64_t settles;   /* post-frame state re-reads of newly adopted nodes */
	size_t settling;    /* nodes that still owe one */
	uint64_t lates;     /* late re-reads of newly adopted nodes (LATE RE-READ) */
	struct wl_event_source *late_timer;
	bool late_armed;
	uint64_t relayouts; /* relayout sweeps started (MOVED WITHOUT A WORD) */
	uint64_t moved;     /* ... nodes whose extents a sweep found changed */
	struct wl_event_source *relayout_timer;
	uint64_t relayout_first; /* CLOCK_MONOTONIC ms of the first frame it waits for; 0: none */
	bool relayout_again; /* a frame came while a sweep was on the bus */
	unsigned sweeping;   /* the sweep's reads not yet freed: one sweep at a time */
	bool freed;          /* a frame callback was answered since the last sweep began */
	bool sweep_counts;   /* the sweep's still reads count (IN TRANSITION) */
	uint64_t settle_at;  /* CLOCK_MONOTONIC ms a node in transition is re-read by; 0: none */
	/* DESCRIBED, above. */
	uint64_t free_at;    /* CLOCK_MONOTONIC ms the app was first free to draw since the
	                      * last frame, move or changed layout; 0: not yet */
	uint64_t swept_at;   /* ... of the last sweep's start */
	bool sweep_clean;    /* nothing moved, or was drawn, since then */
	uint64_t layout;     /* digest of the last pushed tree's nodes and places */
	bool described;      /* the last pushed tree describes the last frame */
	bool described_said; /* ... and upstream.c has been told, since the last push */
	uint64_t transitions; /* nodes a sweep marked in transition (IN TRANSITION) */
	uint64_t settled;    /* ... and nodes a sweep found settled again */
	uint64_t restates;   /* reads of a moved node's states (STATES OF WHAT MOVED) */
	uint64_t walks;     /* root walks started: one per root per embed */
	uint64_t pushes;    /* coalesced pushes */
	uint64_t trees;     /* ... normalized and staged as push_tree (P2.1.5) */
	uint64_t errors;    /* reads the app answered with an error */
	uint64_t retries;   /* reads the daemon refused and the collector re-queued */
	unsigned climbs;    /* climbs under way: at most VITRIN_A11Y_MAX_CLIMBS */
	bool climb_cap_logged;
	uint64_t refreshes; /* nodes a climb re-read whole */
	bool focus_came;     /* since the focused were last asked (FOCUS LEFT WITHOUT A WORD) */
	unsigned refocusing; /* those reads not yet freed */
	uint64_t rechecks;  /* quiet re-reads for SILENT REMOVALS, and of the focused */
	uint64_t silent_drops; /* children a re-read found gone, never announced */
	unsigned reveals;   /* ScrollTo calls not yet answered: at most VITRIN_A11Y_MAX_REVEALS */
};

/* Install the five signal matches on the private bus. Runs right after the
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

/* The shim composed a frame with new pixels from the app (output.c), from
 * any of its surfaces: (re)start the relayout sweep's clock (MOVED WITHOUT A
 * WORD). Not the toplevel's commit: Firefox draws its content in a
 * subsurface, and its toplevel committed twice in a whole corpus session.
 * `changed` is false for a frame composed again with no pixel changed (an app
 * that only asked for a frame callback): what described the last frame
 * describes it too (DESCRIBED). */
void vitrin_a11y_frame_drawn(struct vitrin_shim *s, bool changed);

/* The shim has just answered the frame callbacks it held (upstream.c): the app
 * is free to draw what it has laid out (DESCRIBED). */
void vitrin_a11y_frame_relayed(struct vitrin_shim *s);

/* Ask the app to scroll one node of the mirror into view (P2.3.9): `hex` is
 * the node's `source_key` as `vitrin_shim_seat.reveal_node` carries it, two
 * lowercase hex digits a byte, naming the (bus, path) that a11y_norm.c put on
 * the node's record. Only a node the mirror holds now is asked about, so a key
 * can never address an object this app did not put in its own tree.
 *
 * NULL when Component.ScrollTo was sent; otherwise a word for the delivery
 * trace that says why nothing was. The app's answer is logged and goes no
 * further, because it proves nothing: AccessKit's adapter answers success with
 * no handler behind it, and the node's bounds in a later tree are what the
 * agent goes by. */
const char *vitrin_a11y_reveal(struct vitrin_shim *s, const char *hex, size_t len);

/* The end of one dispatch round of the bus (vitrin_a11y_bus_pump): the
 * coalescing point. */
void vitrin_a11y_round_end(struct vitrin_shim *s);

/* Free the mirror. Runs after the bus connection is gone. Idempotent. */
void vitrin_a11y_finish(struct vitrin_shim *s);

#endif /* VITRIN_A11Y_H */
