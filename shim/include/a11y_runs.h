// SPDX-License-Identifier: MPL-2.0
/*
 * a11y_runs.h -- a text too long for one `value`, cut into runs (P2.2.9,
 * issue #408).
 *
 * A property holds at most 4096 bytes. A node whose text is longer carries it
 * as `text_run` children, in order (docs/protocol/12-semantic-nodes.md, "A
 * text over 4096 bytes"). This file decides where the runs are cut and which
 * run of the last push each one still is; a11y_norm.c encodes them.
 *
 * WHY THE CUTS ARE KEPT AND NOT COMPUTED. Cut from the start every time, a
 * text whose first line grew by a word would put every later cut in another
 * place: every run changes, and the delta is the whole text again. So a table
 * per node remembers the runs, and an update moves only what the edit
 * touched.
 *
 * WHY AT THE PUSH AND NOT AT THE SIGNAL. One change of an app's is often
 * several signals: GTK replaces a buffer by deleting all of it and inserting
 * all of it, and an editor changes every match of a search. Between two
 * pushes only the two texts matter, so the table compares those: the runs
 * before the first difference and after the last one stay, and a run between
 * them stays where its bytes are found again.
 *
 * THE RULES an update holds, which tests/a11y_normalize.c checks over random
 * edits:
 *
 *   - the runs, joined, are the text; each is 1 to 4096 bytes, whole
 *     characters;
 *   - a run whose bytes are found again keeps its id and is not cut again, and
 *     a small edit within one line changes at most two runs (now and then
 *     three, where a line is so long that a cut is inside it);
 *   - a new cut is after a line break (`\n`) where one is in reach, and a cut
 *     that was after one is not kept where it no longer is;
 *   - a small piece is joined to the run before it, or cut again with it when
 *     the two do not fit in one, and never joined to the run after it. Only
 *     text put in before the first run is that run's. So text typed at an end
 *     of a document fills runs, and does not get a run a push.
 *
 * PURE, as a11y_norm.h is, and for the same reason: the fixture tool runs
 * this code.
 */
#ifndef VITRIN_A11Y_RUNS_H
#define VITRIN_A11Y_RUNS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct vitrin_text_run {
	uint32_t id;  /* nonzero, unique in the table, never given to another run */
	uint32_t len; /* bytes */
};

/* The runs of one node's text. All zero is "no runs": the text, if there is
 * one, fits a `value`. */
struct vitrin_text_runs {
	char *text; /* what `runs` cut: the node's text as a property carries it */
	size_t len;
	struct vitrin_text_run *runs;
	size_t n;
	uint32_t last_id;
	bool cut; /* the app's text goes on after `text` */
};

/* Make `t` the runs of `text`, keeping every run of the text it held that is
 * still there. A text of at most VITRIN_TREE_MAX_STRING bytes, or NULL, has
 * none, and the table is emptied; unless `cut` says the app's text goes on
 * after it, which only runs can say. False when memory ran out: `t` is as it
 * was. */
bool vitrin_text_runs_update(struct vitrin_text_runs *t, const char *text, bool cut);

/* Empty `t` and free what it holds. */
void vitrin_text_runs_clear(struct vitrin_text_runs *t);

#endif /* VITRIN_A11Y_RUNS_H */
