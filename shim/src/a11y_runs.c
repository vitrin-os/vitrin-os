/* a11y_runs.c -- a text too long for one `value`, cut into runs (P2.2.9,
 * issue #408). See a11y_runs.h for the rules.
 *
 * SPDX-License-Identifier: MPL-2.0
 */
#define _GNU_SOURCE /* memmem, memrchr */

#include <stdlib.h>
#include <string.h>

#include "a11y_norm.h"
#include "a11y_runs.h"

#define MAX_RUN VITRIN_TREE_MAX_STRING

/* A changed piece shorter than this gets no run of its own beside another:
 * without that, runs an app deletes from would only ever get shorter, and an
 * app that adds a line at a time would get a run for each. */
#define SMALL_PIECE 1024u

/* How far past the place an unchanged run is expected at it is looked for,
 * the shortest run worth looking for (a shorter one is found anywhere), and
 * how many bytes one update looks through before it stops looking: a text
 * replaced by another holds none of its runs. */
#define SEARCH_BYTES 65536u
#define SEARCH_MIN 64u
#define SEARCH_TOTAL (8u * 1024u * 1024u)

/* Where a run of the old text is in the new one. */
#define GONE ((size_t)-1)

void vitrin_text_runs_clear(struct vitrin_text_runs *t) {
	free(t->text);
	free(t->runs);
	memset(t, 0, sizeof(*t));
}

/* Bytes of the first piece of `p`, `n` > MAX_RUN bytes of text: up to the last
 * line break within `goal`, else the first one within MAX_RUN, else `goal`
 * itself, back to a character's first byte. */
static size_t first_piece(const char *p, size_t n) {
	size_t goal = MAX_RUN, least = 1;
	if (n <= 2 * MAX_RUN) {
		/* The last two pieces share what is left, so that neither is full:
		 * the next letter typed into a full run cuts it again. The first is
		 * long enough for the rest to be one run, unless it has to end a
		 * little sooner to end a line or a character. */
		goal = (n + 1) / 2;
		least = n - MAX_RUN;
	}
	const char *nl = memrchr(p + least - 1, '\n', goal - (least - 1));
	if (nl == NULL) {
		nl = memchr(p + goal, '\n', MAX_RUN - goal);
	}
	if (nl == NULL && least > MAX_RUN / 2) {
		nl = memrchr(p + MAX_RUN / 2, '\n', least - MAX_RUN / 2);
	}
	if (nl != NULL) {
		return (size_t)(nl - p) + 1;
	}
	while (((unsigned char)p[goal] & 0xC0) == 0x80) {
		goal--;
	}
	return goal;
}

/* The runs of the text an update builds. */
struct build {
	struct vitrin_text_run *runs;
	size_t n;
	uint32_t last_id;
};

/* Cut `n` bytes at `p`, which no run kept from the old text holds and which
 * follow the last run of `b`. The pieces take the ids of `old`, the runs that
 * were there, and new ids after them. */
static void cut_piece(struct build *b, const char *p, size_t n, const struct vitrin_text_run *old,
		size_t n_old) {
	if (n == 0) {
		return;
	}
	uint32_t again = 0; /* the id of the run before, when it is cut again too */
	if (b->n > 0) {
		struct vitrin_text_run *before = &b->runs[b->n - 1];
		bool small = n < SMALL_PIECE;
		if (small && before->len + n <= MAX_RUN) {
			before->len += (uint32_t)n;
			return;
		}
		/* Text put in where a run ends, when that run is full or ends inside
		 * a line, is cut together with it: the line breaks in reach are in
		 * the run. So is what is left of one run. */
		if (n_old == 0 ? small || p[-1] != '\n' : small && n_old == 1) {
			again = before->id;
			p -= before->len;
			n += before->len;
			b->n--;
		}
	}
	while (n > 0) {
		size_t len = n > MAX_RUN ? first_piece(p, n) : n;
		struct vitrin_text_run *r = &b->runs[b->n++];
		r->len = (uint32_t)len;
		if (again != 0) {
			r->id = again;
			again = 0;
		} else if (n_old > 0) {
			r->id = (old++)->id;
			n_old--;
		} else {
			r->id = ++b->last_id;
		}
		p += len;
		n -= len;
	}
}

/* Where each run of `t` is in the new text `s`, or GONE. In order, and none
 * overlaps another. */
static void find_runs(const struct vitrin_text_runs *t, const char *s, size_t n, size_t *at) {
	size_t most = t->len < n ? t->len : n, head = 0, tail = 0;
	while (head < most && t->text[head] == s[head]) {
		head++;
	}
	while (tail < most - head && t->text[t->len - 1 - tail] == s[n - 1 - tail]) {
		tail++;
	}
	/* The runs that end before the first difference, and those that start
	 * after the last. */
	size_t first = 0, last = t->n, from = 0, to = t->len;
	while (first < last && from + t->runs[first].len <= head) {
		at[first] = from;
		from += t->runs[first++].len;
	}
	while (last > first && t->len - (to - t->runs[last - 1].len) <= tail) {
		to -= t->runs[--last].len;
		at[last] = n - (t->len - to);
	}
	/* Those between: where they would be if nothing changed since the last
	 * one found, and else a little further on. */
	size_t end = n - (t->len - to); /* nothing between may pass it */
	size_t free_from = from, was = from;
	size_t further = SEARCH_BYTES + (n > t->len ? n - t->len : 0), looked = 0;
	for (size_t i = first; i < last; was += t->runs[i++].len) {
		size_t len = t->runs[i].len, expect = free_from + (was - from);
		const char *run = t->text + was, *found = NULL;
		if (expect + len <= end && memcmp(s + expect, run, len) == 0) {
			found = s + expect;
		} else if (len >= SEARCH_MIN && free_from + len <= end && looked < SEARCH_TOTAL) {
			size_t reach = expect + len + further;
			reach = (reach < end ? reach : end) - free_from;
			found = memmem(s + free_from, reach, run, len);
			looked += found != NULL ? (size_t)(found - (s + free_from)) + len : reach;
		}
		at[i] = found != NULL ? (size_t)(found - s) : GONE;
		if (found != NULL) {
			free_from = at[i] + len;
			from = was + len;
		}
	}
	/* A run that began a line and no longer does is cut again, or the cut
	 * before it would stay in the middle of a line. */
	was = 0;
	for (size_t i = 0; i < t->n; was += t->runs[i++].len) {
		bool began = was == 0 || t->text[was - 1] == '\n';
		if (at[i] != GONE && began && at[i] > 0 && s[at[i] - 1] != '\n') {
			at[i] = GONE;
		}
	}
	/* A little text put in before the first run is an edit of that run. */
	if (t->n > 0 && at[0] != GONE && at[0] < SMALL_PIECE && at[0] > 0) {
		at[0] = GONE;
	}
}

bool vitrin_text_runs_update(struct vitrin_text_runs *t, const char *text, bool cut) {
	text = text != NULL ? text : "";
	size_t raw = strlen(text);
	if (raw <= MAX_RUN && !cut) {
		vitrin_text_runs_clear(t); /* cleaning only takes bytes out */
		return true;
	}
	char *s = malloc(raw + 1);
	if (s == NULL) {
		return false;
	}
	size_t n = vitrin_a11y_clean(text, s, raw);
	if (n <= MAX_RUN && !cut) {
		free(s);
		vitrin_text_runs_clear(t);
		return true;
	}
	/* Two new pieces in a row are longer than half a run together, or the
	 * first would have been cut further on. So a gap between kept runs holds
	 * at most one piece, and one for each quarter of a run of its bytes; the
	 * run before it, when it is cut again too, is no longer a kept one. */
	size_t cap = 2 * t->n + n / (MAX_RUN / 4) + 2;
	size_t *at = malloc((t->n + 1) * sizeof(*at));
	struct build b = {.runs = malloc(cap * sizeof(*b.runs)), .last_id = t->last_id};
	if (at == NULL || b.runs == NULL) {
		free(s);
		free(at);
		free(b.runs);
		return false;
	}
	find_runs(t, s, n, at);
	size_t done = 0; /* bytes of `s` that are in a run */
	for (size_t i = 0; i < t->n;) {
		size_t old = i;
		while (i < t->n && at[i] == GONE) {
			i++;
		}
		size_t next = i < t->n ? at[i] : n;
		cut_piece(&b, s + done, next - done, &t->runs[old], i - old);
		if (i < t->n) {
			b.runs[b.n++] = t->runs[i];
			done = next + t->runs[i++].len;
		} else {
			done = n;
		}
	}
	cut_piece(&b, s + done, n - done, NULL, 0);
	free(at);
	free(t->text);
	free(t->runs);
	*t = (struct vitrin_text_runs){
		.text = s, .len = n, .runs = b.runs, .n = b.n, .last_id = b.last_id, .cut = cut};
	return true;
}
