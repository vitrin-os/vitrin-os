/* mock_core.c -- the CORE side of the shim wire, for SHIM-IN-ISOLATION unit
 * testing the C shim's upstream link (P1.6.2).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * THIS IS A MOCK, NOT THE REAL CORE (emphasis added by P1.6.6, issue #106).
 * It is a strict hand-written stand-in that lets the shim be exercised on its
 * own, and every acceptance script that drives it (shim_globals_and_client.sh,
 * upstream_frame_path.sh, seat_input_replay.sh, firefox_bringup.sh,
 * designation_receive.sh, designation_relay.sh) is a shim-only unit check,
 * NOT a milestone integration proof. The milestone
 * proofs run the shipped Rust `vitrind` against this same shim with no mock on
 * any seam -- tests/integration/test_real_app.py (weston, M1.2 exit gate),
 * test_real_gtk.py (GTK), and test_real_firefox.py (Firefox render + globals
 * ledger). When a claim needs the REAL core, it lives there; this file is for
 * exercising the shim standalone, quickly, without a Rust toolchain.
 *
 * This is to `crates/vitrin-core/src/shim.rs` what `crates/vitrin-mock-shim`
 * is to the C shim: a small, deliberately strict peer that lets one side be
 * exercised end to end without the other's whole stack. It exists in C, not
 * Rust, because the shim's CI job must not pull a Rust toolchain onto PATH
 * (shim/ci/install-deps.sh states that as an invariant), so the acceptance
 * proof has to stand on its own.
 *
 * WHAT IT DOES, in the order the protocol does it:
 *
 *   1. socketpair, fork, place the shim's end at fd 3 with FD_CLOEXEC
 *      CLEARED -- byte for byte the spawn contract of P1.5.2
 *      (crates/vitrin-core/src/spawn.rs), including the detail that the shim
 *      is the one obliged to re-arm the flag.
 *   2. send `vitrin_shim_session.configure` as the first message on the
 *      connection, before reading anything.
 *   3. read the shim's requests, VALIDATING EACH ONE THE WAY THE REAL CORE
 *      DOES (see below), and answer `buffer_done` + `frame_done`.
 *   4. print a machine-readable trace of every wire event, so a shell script
 *      can assert on the frame path mechanically instead of eyeballing logs.
 *
 * THE VALIDATION IS THE POINT. Every check below is transcribed from the
 * real core's `handle_attach` / `handle_damage` / `handle_commit`, because a
 * shim that passes a lenient mock and fails the real core has been tested
 * for nothing. In particular the real core answers a violation with
 * log-and-close and NO wire event, so a shim bug there presents as an
 * unexplained disconnect; here it presents as a named FAIL line.
 *
 *   attach   nonzero dimensions; stride >= width * 4; F_GET_SEALS succeeds
 *            (the fd must really be shmem-backed); fd size >= stride*height
 *   damage   only after an attach has ever been seen (bad_order)
 *   commit   likewise; latches pending state; copies the pixels out with
 *            pread, exactly as the core's copy-in does -- never mmap
 *
 * EACH COMMIT IS ALSO MEASURED, not just validated: the copy-in pass reports
 * an FNV-1a digest (did the pixels change?) and the DOMINANT COLOUR with its
 * coverage (what is on screen?). The second one is what the M1.2 verification
 * asks for -- "Firefox smoke: local page rendering a known solid color,
 * assert dominant color" -- and it is deliberately computed here, in the
 * core's own copy-in, rather than by a separate screenshot tool: what gets
 * asserted is then exactly the bytes that crossed the wire.
 *
 * Options exist to make the core behave badly on purpose, which is what the
 * backpressure criterion needs:
 *
 *   --frame-delay MS   sit on `frame_done` for MS -- a slow presenting core
 *   --defer-release    hold `buffer_done` until the NEXT commit, which is
 *                      the dmabuf passthrough timing regime and the case a
 *                      one-slot buffer pool would deadlock on
 *
 * INPUT INJECTION (P1.6.3). `--input FILE` plays a script of
 * `vitrin_shim_seat` events at the shim, which is what turns "the app
 * receives exactly the scripted synthetic events" into an assertion rather
 * than a hope. The script is deliberately written by the test rather than
 * generated here, so the expectation and the stimulus are the same text.
 *
 *   delay MS
 *   motion X Y             physical|emulated
 *   button EVDEV_CODE      pressed|released  physical|emulated
 *   scroll vertical|horizontal V120          physical|emulated
 *   key KEYSYM             pressed|released  physical|emulated
 *   text physical|emulated UTF-8 REST OF LINE  (\n, \t, \\, \xNN escapes)
 *   reveal physical|emulated FILE  (reveal_node with the hex key in FILE; the
 *                                   script waits until FILE is there)
 *
 * WIRE BATCHING. Consecutive script events with no `delay` between them are
 * written to the socket in ONE `send`, and a `delay` is a flush. That is
 * what makes the shim's pointer-frame grouping testable: `vitrin_shim_seat`
 * runs over SOCK_STREAM, which has no message boundaries, so "arrived in one
 * batch" means "arrived in one recvmsg" and nothing else. The real core
 * issues one sendmsg per event and relies on the kernel to coalesce the ones
 * it emits back-to-back -- true in practice, but a race, and a test that
 * depended on winning it would be flaky. Writing them together produces the
 * identical byte stream the shim sees when the race is won, deterministically.
 *
 * Every event is traced on the way out as `EV seat_send ... origin=...`, so
 * the harness can correlate the core's record of what it sent against the
 * shim's record of what it delivered and the client's record of what
 * arrived -- three independent witnesses, which is the only way the origin
 * tag's survival (B2) is checkable without a shim -> core message that does
 * not exist.
 *
 * Playback starts once the shim has forwarded `--input-after-commits`
 * frames, because a commit is the first observable proof that the app has
 * mapped a window: firing input at a realm with nothing in it would test
 * the drop path, not the delivery path.
 *
 * DESIGNATIONS (P2.6.5 / P2.6.7). `--designate PATH` sends the realm
 * `vitrin_shim_session.designation` carrying a descriptor on PATH -- the one
 * core -> shim event that carries an fd -- and the P2.6.7 flags turn it into a
 * schedule: `--designate-count N` of them, `--designate-interval-ms MS` apart,
 * in `--designate-mode read|read_write` on a `--designate-kind file|dir`, the
 * first (and any send with a `--designate-when-exists PATH` of its own) held
 * back until a trigger file the script creates exists. `--designate-paced-by
 * OUT` paces the schedule on the receiving client: OUT is the client's own
 * account (designation_client.c's `--out`), and a send waits while
 * `--designate-max-unread N` (default 1) designations have no `RX` line in OUT
 * yet. Each send opens PATH afresh and prints an `EV designation ...` line
 * naming the id, kind, mode, basename and the subject's `(st_dev, st_ino)`,
 * which is what the relay's acceptance script matches against the receiving
 * client's own fstat. The send is blocking (see the struct comment), so a
 * stalled shim stalls this process rather than losing a designation.
 * `--smuggle-fd` is the hostile variant: the same descriptor on a frame whose
 * signature declares none.
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "vitrin-protocol.h"

#define CORE_FD 3
#define RX_CAP 65536
#define MAX_PENDING_DAMAGE 128
#define MAX_INPUT_EVENTS 128
/* `vitrin_shim_seat.text` is capped at 4096 bytes by the IDL; the encoder
 * refuses more, so the script parser refuses more too. */
#define MAX_INPUT_TEXT 4096
/* `--designate-when-exists` may be repeated once per send it gates; more
 * triggers than this is a script that should be two runs. */
#define MAX_DESIGNATION_TRIGGERS 8
/* `--ask-rows` is repeatable up to this many times. */
#define MAX_ROW_ASKS 8

enum input_kind {
	INPUT_DELAY = 0,
	INPUT_MOTION,
	INPUT_BUTTON,
	INPUT_SCROLL,
	INPUT_KEY,
	INPUT_TEXT,
	INPUT_REVEAL,
};

/* One line of an `--input` script, parsed up front so a malformed script is
 * a startup failure rather than a mid-run surprise. */
struct input_event {
	enum input_kind kind;
	uint32_t origin;
	double x, y;      /* motion */
	uint32_t code;    /* button code / keysym */
	uint32_t state;   /* pressed / released */
	uint32_t axis;    /* scroll */
	int32_t value120; /* scroll */
	int delay_ms;     /* delay */
	char text[MAX_INPUT_TEXT]; /* text; reveal: the key's file, then the key */
	size_t text_len;
};

static volatile sig_atomic_t g_stop = 0;
static void on_signal(int sig) {
	(void)sig;
	g_stop = 1;
}

struct damage_rect {
	int32_t x, y, w, h;
};

struct pending_buffer {
	bool present;
	uint32_t buffer_id;
	int fd;
	uint32_t kind, format, width, height, stride;
};

struct core {
	int fd;
	uint8_t rx[RX_CAP];
	size_t rx_len;

	/* session state */
	bool surface_created;
	uint32_t surface_id;
	bool seat_created;
	uint32_t seat_id;
	uint32_t watermark;
	/* Idle inhibition (D-042, issue #306): what the shim has told this
	 * peer, and how many edges it has sent. The real core keeps exactly this
	 * one bit per realm and no count; the edge counter is this peer's own, so
	 * a shim relaying levels instead of edges is observable. */
	bool idle_held;
	unsigned long long idle_edges;

	/* surface pending state (Wayland's double-buffered model) */
	bool ever_attached;
	struct pending_buffer pending;
	struct damage_rect damage[MAX_PENDING_DAMAGE];
	int damage_len;

	/* deferred dispositions */
	bool defer_release;
	uint32_t retained_id;
	int retained_fd;

	/* pacing */
	int frame_delay_ms;
	bool frame_due;
	struct timespec frame_at;

	/* scripted seat input */
	struct input_event input[MAX_INPUT_EVENTS];
	int input_len;
	int input_next;
	uint64_t input_after_commits;
	int64_t input_due_ms; /* -1 until playback has been armed */
	uint64_t seat_sends;
	/* Events encoded but not yet written: everything the script asked for
	 * since the last `delay`. Big enough for two maximal `text` payloads, so
	 * a burst of ordinary pointer/key events is never split by capacity;
	 * anything larger flushes early, which costs a batch boundary and
	 * nothing else. */
	uint8_t seat_batch[2 * (MAX_INPUT_TEXT + 64)];
	size_t seat_batch_len;

	/* --dump-frame: write the Nth committed frame out as a binary PPM, for
	 * looking at with human eyes. The acceptance criteria are all asserted
	 * on bytes (dominant colour, digest, damage), which is what makes them
	 * mechanical -- but "Firefox renders in the realm" is a claim somebody
	 * will eventually want to SEE rather than read a hex triple of, and
	 * nothing else in the tree can produce a picture: vitrind never spawns a
	 * shim yet, so there is no nested window to screenshot.
	 *
	 * PPM (P6) rather than PNG deliberately: a header plus raw RGB bytes
	 * needs no codec, and this binary links nothing but libc on purpose --
	 * the shim CI job must not pull a Rust toolchain, and it should not grow
	 * an image library either. Converting to PNG is the viewer's problem. */
	const char *dump_path;
	uint64_t dump_at;
	/* --tree-out: the last push_tree's payload, for a test that reads what the
	 * shim says as an agent would, with the SDK's decoder. */
	const char *tree_out;

	/* --designate (P2.6.5, issue #189): the one core -> shim event that
	 * carries a descriptor. `designate_fd` is opened before the fork as the
	 * run's proof that the path is openable at all; the descriptor each
	 * `designation` actually carries is opened AFRESH per send (P2.6.7,
	 * issue #191, `send_designation`), so N designations of one path are N
	 * distinct open file descriptions, each with its own offset -- which is
	 * what the real core produces, one `open()` per human choice.
	 *
	 * THE DELAY SELECTS WHICH RECEIVE PATH IS EXERCISED, and no longer avoids
	 * a broken one. The shim reads `configure` SYNCHRONOUSLY and only then
	 * puts the core link on its event loop, so an event landing in the same
	 * recvmsg as `configure` is already in the shim's reassembly buffer with
	 * nothing left in the socket to wake a level-triggered loop. That used to
	 * strand it; `vitrin_wire_arm` now drains the buffer before it returns
	 * (see the comment there), so `--designate-after-ms 0` is a legitimate run
	 * that exercises the DRAIN path. The 500 ms default exercises the ordinary
	 * ARMED path instead, which is the steady state a real designation lands
	 * in -- a human has to look at a picker first.
	 *
	 * THE SEND IS BLOCKING. `core_send_with_fd` writes to the shim's socketpair
	 * with no MSG_DONTWAIT and no timeout, so a shim that has stopped reading
	 * its core link stalls THIS process in `sendmsg` rather than losing a
	 * designation: backpressure from a wedged shim shows up in a test as a mock
	 * core that never reaches its next `EV designation` line (and then its
	 * `--run-ms` deadline), never as a `SUMMARY` whose `designated=` is short
	 * with no failure named. That is the honest shape -- the real core's send
	 * is bounded too, and a shim that blocks it is the bug, not the count. */
	const char *designate_path;
	int designate_fd;
	/* The schedule (P2.6.7, issue #191). `designate_count` sends in total,
	 * `designate_interval_ms` apart once the first is due; `designate_at_ms` is
	 * when the NEXT one is due, or -1 while nothing is armed. The first send
	 * (and any send whose index has a `--designate-when-exists` trigger of its
	 * own) is armed only once its trigger path exists, plus
	 * `designate_after_ms`; a send with no trigger of its own is due
	 * `designate_interval_ms` after the previous one, measured from that one's
	 * DUE time rather than from its send time, so a run that fell behind
	 * catches up instead of drifting. */
	uint64_t designate_count;
	int64_t designate_interval_ms;
	int64_t designate_after_ms;
	int64_t designate_at_ms;
	uint64_t designated;
	uint32_t next_designation_id;
	vitrin_powerbox_mode_t designate_mode;
	vitrin_powerbox_kind_t designate_kind;
	/* `--designate-when-exists PATH`, repeatable: trigger i gates send i. A
	 * script creates the path only after it has taken whatever measurement
	 * must precede the send (the relay acceptance script's baseline census),
	 * which turns "before the mock core sends" from a sleep into a fact. It is
	 * polled once per loop iteration, so the trigger latency is bounded by the
	 * poll timeout (50 ms) and nothing else. */
	const char *designate_trigger[MAX_DESIGNATION_TRIGGERS];
	int designate_triggers;
	/* `--designate-paced-by OUT`: the closed loop. `designate_interval_ms`
	 * alone is an OPEN one -- it sends on the clock whether or not anyone is
	 * reading -- and the relay drops a client whose queue fills, so a run
	 * longer than that queue is a race between this process and the client,
	 * decided by the host (issue #354). With a path here, a send waits while
	 * `designate_max_unread` designations have no receipt from the client yet.
	 * Kept well below what the queue holds, that is a client which keeps up on
	 * any host, and only the relay can end its connection; kept above 1, the
	 * relay still has to queue, in order, behind a client that is a few behind.
	 *
	 * Read incrementally: `receipts` counts the complete lines that start with
	 * DESIGNATION_RECEIPT, `receipt_col` is the position in the line being
	 * read, or -1 once that line cannot be one. Opened on first use, which is
	 * after the client created it (the shim spawns the client; the first send
	 * waits for no receipt). */
	const char *designate_paced_by;
	uint64_t designate_max_unread;
	int receipts_fd;
	uint64_t receipts;
	int receipt_col;

	/* --smuggle-fd: send the descriptor on a frame whose SIGNATURE has none,
	 * with the header's own `fd_count` set to 1 so the transport hands it up
	 * rather than rejecting it as unsolicited. That is `fd_violation`'s first
	 * disjunct (conventions 2.4), which only the layer holding the signature
	 * table can see -- a hostile core, modelled here so the shim's answer to
	 * one is a measured fact and not a code-reading. */
	bool smuggle_fd;
	bool smuggled;

	/* push_tree (P2.1.5): the envelope the real core checks, checked here
	 * the same way so a shim that sends a bad one is a named FAIL. */
	uint32_t tree_version;
	/* mark_described arrived since the last commit. */
	bool next_described;
	/* The producer set_tree_source named for the next push_tree (P2.5.5):
	 * 0 for none, else a vitrin_shim_surface.tree_source value. */
	uint32_t next_tree_source;
	uint64_t trees;

	/* --ask-rows (P2.5.7): what to ask the shim for, once after every commit
	 * that latched a tree with nodes, and the serials it has not answered. */
	struct {
		char key[511]; /* the container's source_key, in hex */
		uint32_t first, count;
	} asks[MAX_ROW_ASKS];
	int n_asks;
	bool tree_latching;
	uint32_t rows_serial;
	uint32_t rows_open[64];
	int n_rows_open;
	/* --ask-again: ask once more, the moment the shim first declines. */
	bool ask_again;

	/* accounting the acceptance script asserts on */
	uint64_t commits;
	uint64_t frame_dones;
	uint64_t buffer_dones;
	int inflight;
	int max_inflight;
	uint64_t last_damage_area;
	int last_damage_rects;

	int failures;
};

/* One core, at file scope rather than on main's stack: the parsed input
 * script lives inside it and a script of 128 maximal `text` payloads is
 * half a megabyte, which is not a stack frame. Parsing straight into it
 * also means the script is loaded before the fork, with no copy. */
static struct core g_core;

static void trace(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void trace(const char *fmt, ...) {
	va_list ap;
	va_start(ap, fmt);
	vprintf(fmt, ap);
	va_end(ap);
	putchar('\n');
	fflush(stdout);
}

static void fail(struct core *c, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
static void fail(struct core *c, const char *fmt, ...) {
	va_list ap;
	printf("FAIL ");
	va_start(ap, fmt);
	vprintf(fmt, ap);
	va_end(ap);
	putchar('\n');
	fflush(stdout);
	c->failures++;
}

static int64_t now_ms(void) {
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

/* ---- sending (core -> shim) ------------------------------------------ */

/* One sendmsg carrying a frame and the single descriptor its header declares,
 * which is how the real core delivers `designation` -- the fd rides the frame's
 * FIRST bytes so the receiver's positional matching holds by construction
 * (conventions 2.2). Only one message in v0 needs this; everything else goes
 * through `core_send` below. */
static bool core_send_with_fd(struct core *c, const uint8_t *frame, size_t len, int fd) {
	union {
		struct cmsghdr align;
		char buf[CMSG_SPACE(sizeof(int))];
	} control;
	memset(&control, 0, sizeof(control));
	struct iovec iov = {.iov_base = (void *)(uintptr_t)frame, .iov_len = len};
	struct msghdr msg = {
		.msg_iov = &iov,
		.msg_iovlen = 1,
		.msg_control = control.buf,
		.msg_controllen = sizeof(control.buf),
	};
	struct cmsghdr *cm = CMSG_FIRSTHDR(&msg);
	cm->cmsg_level = SOL_SOCKET;
	cm->cmsg_type = SCM_RIGHTS;
	cm->cmsg_len = CMSG_LEN(sizeof(int));
	memcpy(CMSG_DATA(cm), &fd, sizeof(int));

	ssize_t n;
	do {
		n = sendmsg(c->fd, &msg, MSG_NOSIGNAL);
	} while (n < 0 && errno == EINTR);
	if (n < 0) {
		return false;
	}
	/* A short first write would have taken the ancillary data with it and left
	 * the tail to a plain send(). Not handled, and not silently: every frame
	 * this program sends is tens of bytes into an empty socketpair buffer, so a
	 * partial write here means something this code does not model. */
	return (size_t)n == len;
}

static bool core_send(struct core *c, const uint8_t *frame, size_t len) {
	size_t sent = 0;
	while (sent < len) {
		ssize_t n = send(c->fd, frame + sent, len - sent, MSG_NOSIGNAL);
		if (n < 0) {
			if (errno == EINTR) {
				continue;
			}
			return false;
		}
		sent += (size_t)n;
	}
	return true;
}

static void send_configure(struct core *c, const char *realm, uint32_t w, uint32_t h) {
	uint8_t buf[256];
	vitrin_shim_session_evt_configure_t ev = {
		.realm = {.len = (uint32_t)strlen(realm), .data = (const uint8_t *)realm},
		.width = w,
		.height = h,
	};
	int32_t n = vitrin_shim_session_evt_configure_encode(&ev, 1, buf, sizeof(buf));
	if (n < 0 || !core_send(c, buf, (size_t)n)) {
		fail(c, "cannot send configure");
	}
}

/* `vitrin_shim_session.designation`: hand the realm one designated descriptor.
 *
 * The name is fixed rather than configurable because the acceptance scripts
 * grep the shim's log and the client's account for it; it is a BASENAME, never
 * a path -- the IDL is explicit that no path crosses this wire -- so it is
 * deliberately not derived from `--designate`'s argument. `designation_id`
 * starts at MOCK_DESIGNATION_ID and counts up by one per send (P2.6.7), the
 * way the real core's session-global counter does, so a run of N designations
 * hands the relay N ids a script can match one-to-one against the client's
 * `RX` lines; the first id is the constant designation_receive.sh has always
 * grepped for.
 *
 * Each send opens the path AFRESH with the flags the mode and kind imply
 * (O_RDONLY or O_RDWR; O_DIRECTORY for a directory, always O_RDONLY because a
 * directory cannot be opened for writing and `read_write` on a directory is a
 * statement about what may be created UNDER it), fstats it, and prints the
 * `(st_dev, st_ino)` pair BEFORE sending -- the identity the client on the far
 * side of the relay reports from its own fstat of what it received, which is
 * how "the app got the file the core designated" becomes a comparison of two
 * inode numbers rather than of two log lines that agree by construction. */
#define MOCK_DESIGNATION_ID 4242u
#define MOCK_DESIGNATION_NAME "designated.txt"

static const char *designate_kind_name(vitrin_powerbox_kind_t kind) {
	return kind == VITRIN_POWERBOX_KIND_DIRECTORY ? "directory" : "file";
}

static const char *designate_mode_name(vitrin_powerbox_mode_t mode) {
	return mode == VITRIN_POWERBOX_MODE_READ_WRITE ? "read_write" : "read";
}

/* The one `open()` the mode and kind imply, shared by the pre-fork check and
 * every send so the two cannot disagree about what "openable" means. */
static int open_designate_subject(const struct core *c) {
	int flags = O_CLOEXEC;
	if (c->designate_kind == VITRIN_POWERBOX_KIND_DIRECTORY) {
		flags |= O_RDONLY | O_DIRECTORY;
	} else if (c->designate_mode == VITRIN_POWERBOX_MODE_READ_WRITE) {
		flags |= O_RDWR;
	} else {
		flags |= O_RDONLY;
	}
	return open(c->designate_path, flags);
}

static void send_designation(struct core *c) {
	int fd = open_designate_subject(c);
	if (fd < 0) {
		fail(c, "cannot open %s to designate: %s", c->designate_path, strerror(errno));
		return;
	}
	struct stat st;
	if (fstat(fd, &st) != 0) {
		fail(c, "cannot fstat %s: %s", c->designate_path, strerror(errno));
		close(fd);
		return;
	}
	uint32_t id = c->next_designation_id++;
	uint8_t buf[512];
	vitrin_shim_session_evt_designation_t ev = {
		.fd = -1, /* rides SCM_RIGHTS; never written to the byte buffer */
		.designation_id = id,
		.kind = c->designate_kind,
		.mode = c->designate_mode,
		.name = {
			.len = (uint32_t)strlen(MOCK_DESIGNATION_NAME),
			.data = (const uint8_t *)MOCK_DESIGNATION_NAME,
		},
	};
	/* Printed BEFORE the send, so a send that blocks (a shim that stopped
	 * reading, see the struct comment) leaves this line as the last thing the
	 * core said, which is the diagnosis. */
	trace("EV designation designation_id=%u kind=%s mode=%s name=%s st_dev=%llu st_ino=%llu",
		id, designate_kind_name(c->designate_kind), designate_mode_name(c->designate_mode),
		MOCK_DESIGNATION_NAME, (unsigned long long)st.st_dev, (unsigned long long)st.st_ino);
	int32_t n = vitrin_shim_session_evt_designation_encode(&ev, 1u, buf, sizeof(buf));
	if (n < 0 || !core_send_with_fd(c, buf, (size_t)n, fd)) {
		fail(c, "cannot send designation %u", id);
		close(fd);
		return;
	}
	/* Closed the instant the kernel has it: the receiver holds its own now, and
	 * a copy kept here would make the acceptance script's descriptor census
	 * count this process's leak as the shim's. */
	close(fd);
	c->designated++;
}

/* How designation_client.c starts the line it writes for each designation it
 * received. */
#define DESIGNATION_RECEIPT "RX "

/* Whether the paced client is close enough behind for another send. Always
 * true without `--designate-paced-by`. A line counts once its newline is there,
 * so a line caught half-written is counted on the next look. */
static bool client_keeps_up(struct core *c) {
	if (c->designate_paced_by == NULL ||
			c->designated - c->receipts < c->designate_max_unread) {
		return true;
	}
	if (c->receipts_fd < 0) {
		c->receipts_fd = open(c->designate_paced_by, O_RDONLY | O_CLOEXEC);
		if (c->receipts_fd < 0) {
			return false; /* no account yet, so no receipt; looked at again */
		}
	}
	const int want = (int)strlen(DESIGNATION_RECEIPT);
	char buf[4096];
	ssize_t n;
	while ((n = read(c->receipts_fd, buf, sizeof(buf))) > 0) {
		for (ssize_t i = 0; i < n; i++) {
			if (buf[i] == '\n') {
				c->receipts += c->receipt_col == want;
				c->receipt_col = 0;
			} else if (c->receipt_col >= 0 && c->receipt_col < want) {
				c->receipt_col = buf[i] == DESIGNATION_RECEIPT[c->receipt_col]
					? c->receipt_col + 1 : -1;
			}
		}
	}
	return c->designated - c->receipts < c->designate_max_unread;
}

/* The schedule, evaluated once per loop iteration. Arms the next send when
 * its trigger (if it has one) exists, then sends every designation that is
 * due -- in a loop, so an interval shorter than the poll granularity still
 * delivers the count asked for rather than one per iteration. Returns the
 * milliseconds until the next armed send is due, or -1 when nothing is armed,
 * which is what clamps the main loop's poll timeout: a send due in 1 ms must
 * not wait behind a 50 ms poll. A send that is due but held back by
 * `--designate-paced-by` is looked at again in 1 ms. */
static int64_t pump_designations(struct core *c) {
	if (c->designate_path == NULL || c->smuggle_fd || c->designated >= c->designate_count) {
		return -1;
	}
	if (c->designate_at_ms < 0) {
		int idx = (int)c->designated;
		if (idx < c->designate_triggers) {
			if (access(c->designate_trigger[idx], F_OK) != 0) {
				return -1; /* not yet; polled again next iteration */
			}
			trace("EV designation_trigger index=%d path=%s", idx, c->designate_trigger[idx]);
		}
		c->designate_at_ms = now_ms() + c->designate_after_ms;
	}
	while (c->designated < c->designate_count && now_ms() >= c->designate_at_ms) {
		if (!client_keeps_up(c)) {
			return 1;
		}
		send_designation(c);
		if (c->failures > 0) {
			return -1;
		}
		int idx = (int)c->designated;
		if (idx < c->designate_triggers) {
			/* The next send has its own trigger: disarm and wait for it. */
			c->designate_at_ms = -1;
			return -1;
		}
		c->designate_at_ms += c->designate_interval_ms;
	}
	if (c->designated >= c->designate_count) {
		return -1;
	}
	int64_t due_in = c->designate_at_ms - now_ms();
	return due_in < 0 ? 0 : due_in;
}

/* --smuggle-fd: a `frame_done` -- an event whose signature declares NO
 * descriptor -- with `fd_count` hand-set to 1 and a real fd attached.
 *
 * The header is patched rather than a bespoke frame hand-rolled, so what
 * reaches the shim is a legitimate, decodable event that lies in exactly one
 * byte. The transport cannot catch this: `fd_count == 1` and one descriptor
 * arrived, so positional matching is satisfied. Only the layer that knows
 * `frame_done` has no fd argument can, and conventions 2.4 says what it must
 * do about it. Returns with the descriptor given away either way. */
static void send_smuggled_fd(struct core *c) {
	uint8_t buf[64];
	vitrin_shim_surface_evt_frame_done_t ev = {.time_ms = (uint32_t)now_ms()};
	int32_t n = vitrin_shim_surface_evt_frame_done_encode(&ev, c->surface_id,
		buf, sizeof(buf));
	if (n < 0) {
		fail(c, "cannot encode the frame carrying a smuggled descriptor");
		return;
	}
	vitrin_frame_header_t hdr;
	if (vitrin_frame_header_decode(buf, (size_t)n, &hdr) != VITRIN_DECODE_OK) {
		fail(c, "cannot re-read the header of the frame just encoded");
		return;
	}
	hdr.fd_count = 1u;
	vitrin_frame_header_encode(&hdr, buf);
	if (!core_send_with_fd(c, buf, (size_t)n, c->designate_fd)) {
		fail(c, "cannot send the frame carrying a smuggled descriptor");
		return;
	}
	close(c->designate_fd);
	c->designate_fd = -1;
	c->smuggled = true;
	trace("EV smuggled_fd object_id=%u opcode=%u", hdr.object_id, hdr.opcode);
}

static void send_buffer_done(struct core *c, uint32_t buffer_id, uint32_t status) {
	uint8_t buf[64];
	vitrin_shim_surface_evt_buffer_done_t ev = {
		.buffer_id = buffer_id,
		.status = (vitrin_shim_surface_buffer_status_t)status,
	};
	int32_t n = vitrin_shim_surface_evt_buffer_done_encode(&ev, c->surface_id, buf, sizeof(buf));
	if (n < 0 || !core_send(c, buf, (size_t)n)) {
		fail(c, "cannot send buffer_done");
		return;
	}
	c->buffer_dones++;
	trace("EV buffer_done buffer_id=%u status=%u", buffer_id, status);
}

static void send_frame_done(struct core *c) {
	uint8_t buf[64];
	vitrin_shim_surface_evt_frame_done_t ev = {.time_ms = (uint32_t)now_ms()};
	int32_t n = vitrin_shim_surface_evt_frame_done_encode(&ev, c->surface_id, buf, sizeof(buf));
	if (n < 0 || !core_send(c, buf, (size_t)n)) {
		fail(c, "cannot send frame_done");
		return;
	}
	c->frame_dones++;
	c->inflight--;
	trace("EV frame_done time_ms=%u inflight=%d", ev.time_ms, c->inflight);
}

/* ---- scripted seat input (core -> shim) ------------------------------- */

static const char *origin_name(uint32_t o) {
	return o == VITRIN_SHIM_SEAT_ORIGIN_PHYSICAL ? "physical" : "emulated";
}

static bool parse_origin(const char *tok, uint32_t *out) {
	if (tok == NULL) {
		return false;
	}
	if (strcmp(tok, "physical") == 0) {
		*out = VITRIN_SHIM_SEAT_ORIGIN_PHYSICAL;
		return true;
	}
	if (strcmp(tok, "emulated") == 0) {
		*out = VITRIN_SHIM_SEAT_ORIGIN_EMULATED;
		return true;
	}
	return false;
}

static bool parse_state(const char *tok, uint32_t *out) {
	if (tok == NULL) {
		return false;
	}
	if (strcmp(tok, "pressed") == 0) {
		*out = 1;
		return true;
	}
	if (strcmp(tok, "released") == 0) {
		*out = 0;
		return true;
	}
	return false;
}

static int hexval(char ch) {
	if (ch >= '0' && ch <= '9') { return ch - '0'; }
	if (ch >= 'a' && ch <= 'f') { return ch - 'a' + 10; }
	if (ch >= 'A' && ch <= 'F') { return ch - 'A' + 10; }
	return -1;
}

/* Copy a script line's text payload, expanding the escapes the script format
 * defines. `\n` and `\t` matter specifically: the IDL requires the shim to
 * render them as Return and Tab, so a script has to be able to contain them
 * without containing a literal newline. `\xNN` matters for the opposite
 * reason: the shim must NOT render any other control character as a
 * keystroke, and a test of that has to be able to put a raw 0x08 or 0x1b in
 * a payload while the script file itself stays readable. */
static size_t unescape(const char *in, char *out, size_t cap) {
	size_t n = 0;
	for (const char *p = in; *p != '\0' && n + 1 < cap; p++) {
		if (*p != '\\' || p[1] == '\0') {
			out[n++] = *p;
			continue;
		}
		p++;
		switch (*p) {
		case 'n': out[n++] = '\n'; break;
		case 't': out[n++] = '\t'; break;
		case '\\': out[n++] = '\\'; break;
		case 'x': {
			/* Exactly two hex digits. `hi >= 0` proves p[1] is not the
			 * terminator, so reading p[2] stays inside the string. */
			int hi = hexval(p[1]);
			int lo = hi >= 0 ? hexval(p[2]) : -1;
			if (lo < 0) {
				goto literal;
			}
			out[n++] = (char)(unsigned char)(hi * 16 + lo);
			p += 2;
			break;
		}
		default:
		literal:
			out[n++] = '\\';
			if (n + 1 < cap) {
				out[n++] = *p;
			}
			break;
		}
	}
	out[n] = '\0';
	return n;
}

/* Parse the whole script before anything is spawned. A bad script must fail
 * the run loudly, not silently deliver fewer events than the assertions
 * expect. */
static bool load_input_script(struct core *c, const char *path) {
	FILE *f = fopen(path, "r");
	if (f == NULL) {
		fprintf(stderr, "cannot open input script %s: %s\n", path, strerror(errno));
		return false;
	}
	char line[MAX_INPUT_TEXT + 256];
	int lineno = 0;
	bool ok = true;
	while (fgets(line, sizeof(line), f) != NULL) {
		lineno++;
		char *nl = strchr(line, '\n');
		if (nl != NULL) {
			*nl = '\0';
		}
		char *p = line;
		while (*p == ' ' || *p == '\t') {
			p++;
		}
		if (*p == '\0' || *p == '#') {
			continue;
		}
		if (c->input_len >= MAX_INPUT_EVENTS) {
			fprintf(stderr, "input script %s:%d: more than %d events\n",
				path, lineno, MAX_INPUT_EVENTS);
			ok = false;
			break;
		}
		struct input_event *ev = &c->input[c->input_len];
		memset(ev, 0, sizeof(*ev));

		char *save = NULL;
		char *verb = strtok_r(p, " \t", &save);
		if (verb == NULL) {
			continue;
		}
		if (strcmp(verb, "delay") == 0) {
			char *ms = strtok_r(NULL, " \t", &save);
			if (ms == NULL) { ok = false; }
			ev->kind = INPUT_DELAY;
			ev->delay_ms = ms != NULL ? atoi(ms) : 0;
		} else if (strcmp(verb, "motion") == 0) {
			char *xs = strtok_r(NULL, " \t", &save);
			char *ys = strtok_r(NULL, " \t", &save);
			char *os = strtok_r(NULL, " \t", &save);
			ok = ok && xs != NULL && ys != NULL && parse_origin(os, &ev->origin);
			ev->kind = INPUT_MOTION;
			ev->x = xs != NULL ? atof(xs) : 0;
			ev->y = ys != NULL ? atof(ys) : 0;
		} else if (strcmp(verb, "button") == 0) {
			char *cs = strtok_r(NULL, " \t", &save);
			char *ss = strtok_r(NULL, " \t", &save);
			char *os = strtok_r(NULL, " \t", &save);
			ok = ok && cs != NULL && parse_state(ss, &ev->state) &&
				parse_origin(os, &ev->origin);
			ev->kind = INPUT_BUTTON;
			ev->code = cs != NULL ? (uint32_t)strtoul(cs, NULL, 0) : 0;
		} else if (strcmp(verb, "scroll") == 0) {
			char *as = strtok_r(NULL, " \t", &save);
			char *vs = strtok_r(NULL, " \t", &save);
			char *os = strtok_r(NULL, " \t", &save);
			ok = ok && as != NULL && vs != NULL && parse_origin(os, &ev->origin);
			ev->kind = INPUT_SCROLL;
			ev->axis = (as != NULL && strcmp(as, "horizontal") == 0)
				? VITRIN_ACTUATOR_POINTER_AXIS_HORIZONTAL
				: VITRIN_ACTUATOR_POINTER_AXIS_VERTICAL;
			ev->value120 = vs != NULL ? (int32_t)strtol(vs, NULL, 0) : 0;
		} else if (strcmp(verb, "key") == 0) {
			char *ks = strtok_r(NULL, " \t", &save);
			char *ss = strtok_r(NULL, " \t", &save);
			char *os = strtok_r(NULL, " \t", &save);
			ok = ok && ks != NULL && parse_state(ss, &ev->state) &&
				parse_origin(os, &ev->origin);
			ev->kind = INPUT_KEY;
			ev->code = ks != NULL ? (uint32_t)strtoul(ks, NULL, 0) : 0;
		} else if (strcmp(verb, "text") == 0) {
			char *os = strtok_r(NULL, " \t", &save);
			ok = ok && parse_origin(os, &ev->origin);
			ev->kind = INPUT_TEXT;
			/* The rest of the line, verbatim -- spaces included. */
			ev->text_len = unescape(save != NULL ? save : "", ev->text, sizeof(ev->text));
		} else if (strcmp(verb, "reveal") == 0) {
			char *os = strtok_r(NULL, " \t", &save);
			ok = ok && save != NULL && *save != '\0' && parse_origin(os, &ev->origin);
			ev->kind = INPUT_REVEAL;
			/* The rest of the line: the file the key will be in. */
			snprintf(ev->text, sizeof(ev->text), "%s", save != NULL ? save : "");
		} else {
			fprintf(stderr, "input script %s:%d: unknown verb '%s'\n", path, lineno, verb);
			ok = false;
		}
		if (!ok) {
			fprintf(stderr, "input script %s:%d: malformed\n", path, lineno);
			break;
		}
		c->input_len++;
	}
	fclose(f);
	return ok;
}

/* Write everything the script has produced since the last flush as ONE
 * socket write, so the shim receives it in one recvmsg and the frame-grouping
 * rule it applies per batch is exercised deterministically. */
static void flush_seat_batch(struct core *c) {
	if (c->seat_batch_len == 0) {
		return;
	}
	size_t len = c->seat_batch_len;
	c->seat_batch_len = 0;
	if (!core_send(c, c->seat_batch, len)) {
		fail(c, "cannot send a %zu-byte seat event batch", len);
	}
}

static void send_seat_event(struct core *c, const struct input_event *ev) {
	uint8_t buf[MAX_INPUT_TEXT + 64];
	int32_t n = -1;

	switch (ev->kind) {
	case INPUT_MOTION: {
		vitrin_shim_seat_evt_motion_t m = {
			.x = vitrin_fixed_from_double(ev->x),
			.y = vitrin_fixed_from_double(ev->y),
			.origin = (vitrin_shim_seat_origin_t)ev->origin,
		};
		n = vitrin_shim_seat_evt_motion_encode(&m, c->seat_id, buf, sizeof(buf));
		if (n > 0) {
			trace("EV seat_send n=%llu event=motion origin=%s x=%.3f y=%.3f",
				(unsigned long long)(c->seat_sends + 1), origin_name(ev->origin),
				ev->x, ev->y);
		}
		break;
	}
	case INPUT_BUTTON: {
		vitrin_shim_seat_evt_button_t m = {
			.button = ev->code,
			.state = (vitrin_actuator_pointer_button_state_t)ev->state,
			.origin = (vitrin_shim_seat_origin_t)ev->origin,
		};
		n = vitrin_shim_seat_evt_button_encode(&m, c->seat_id, buf, sizeof(buf));
		if (n > 0) {
			trace("EV seat_send n=%llu event=button origin=%s button=%u state=%s",
				(unsigned long long)(c->seat_sends + 1), origin_name(ev->origin),
				ev->code, ev->state ? "pressed" : "released");
		}
		break;
	}
	case INPUT_SCROLL: {
		vitrin_shim_seat_evt_scroll_t m = {
			.axis = (vitrin_actuator_pointer_axis_t)ev->axis,
			.value120 = ev->value120,
			.origin = (vitrin_shim_seat_origin_t)ev->origin,
		};
		n = vitrin_shim_seat_evt_scroll_encode(&m, c->seat_id, buf, sizeof(buf));
		if (n > 0) {
			trace("EV seat_send n=%llu event=scroll origin=%s axis=%s value120=%d",
				(unsigned long long)(c->seat_sends + 1), origin_name(ev->origin),
				ev->axis == VITRIN_ACTUATOR_POINTER_AXIS_HORIZONTAL
					? "horizontal" : "vertical",
				ev->value120);
		}
		break;
	}
	case INPUT_KEY: {
		vitrin_shim_seat_evt_key_t m = {
			.keysym = ev->code,
			.state = (vitrin_shim_seat_key_state_t)ev->state,
			.origin = (vitrin_shim_seat_origin_t)ev->origin,
		};
		n = vitrin_shim_seat_evt_key_encode(&m, c->seat_id, buf, sizeof(buf));
		if (n > 0) {
			trace("EV seat_send n=%llu event=key origin=%s keysym=0x%08x state=%s",
				(unsigned long long)(c->seat_sends + 1), origin_name(ev->origin),
				ev->code, ev->state ? "pressed" : "released");
		}
		break;
	}
	case INPUT_TEXT: {
		vitrin_shim_seat_evt_text_t m = {
			.text = {.len = (uint32_t)ev->text_len, .data = (const uint8_t *)ev->text},
			.origin = (vitrin_shim_seat_origin_t)ev->origin,
		};
		n = vitrin_shim_seat_evt_text_encode(&m, c->seat_id, buf, sizeof(buf));
		if (n > 0) {
			trace("EV seat_send n=%llu event=text origin=%s bytes=%zu",
				(unsigned long long)(c->seat_sends + 1), origin_name(ev->origin),
				ev->text_len);
		}
		break;
	}
	case INPUT_REVEAL: {
		vitrin_shim_seat_evt_reveal_node_t m = {
			.source_key = {.len = (uint32_t)ev->text_len, .data = (const uint8_t *)ev->text},
			.origin = (vitrin_shim_seat_origin_t)ev->origin,
		};
		n = vitrin_shim_seat_evt_reveal_node_encode(&m, c->seat_id, buf, sizeof(buf));
		if (n > 0) {
			trace("EV seat_send n=%llu event=reveal_node origin=%s key=%.*s",
				(unsigned long long)(c->seat_sends + 1), origin_name(ev->origin),
				(int)ev->text_len, ev->text);
		}
		break;
	}
	case INPUT_DELAY:
	default:
		return;
	}

	if (n < 0) {
		fail(c, "cannot encode seat event kind %d", (int)ev->kind);
		return;
	}
	/* Append to the pending batch rather than writing now -- see the wire
	 * batching note at the top of this file. Flushing when the frame does
	 * not fit keeps the buffer bounded without ever splitting a frame. */
	if (c->seat_batch_len + (size_t)n > sizeof(c->seat_batch)) {
		flush_seat_batch(c);
	}
	memcpy(c->seat_batch + c->seat_batch_len, buf, (size_t)n);
	c->seat_batch_len += (size_t)n;
	c->seat_sends++;
}

/* A `reveal`'s key, read from the file its script line names once the file is
 * there: a node's key holds the bus name the app is given when it connects, so
 * no script written beforehand can state one. Whoever writes the file renames
 * it into place, so it is read whole or not at all. */
static bool read_reveal_key(struct input_event *ev) {
	FILE *f = fopen(ev->text, "r");
	if (f == NULL) {
		return false;
	}
	char key[sizeof(ev->text)];
	size_t n = fread(key, 1, sizeof(key) - 1, f);
	fclose(f);
	memcpy(ev->text, key, n);
	ev->text[n] = '\0';
	ev->text_len = n;
	return true;
}

/* Advance the script. Called once per poll iteration; playback is armed by
 * the shim's Nth commit and paced by the script's own `delay` entries. */
static void pump_input(struct core *c) {
	if (c->input_len == 0 || c->input_next >= c->input_len || !c->seat_created) {
		return;
	}
	if (c->input_due_ms < 0) {
		if (c->commits < c->input_after_commits) {
			return;
		}
		c->input_due_ms = now_ms();
		trace("EV input_armed after_commits=%llu events=%d",
			(unsigned long long)c->commits, c->input_len);
	}
	while (c->input_next < c->input_len && now_ms() >= c->input_due_ms) {
		struct input_event *ev = &c->input[c->input_next];
		if (ev->kind == INPUT_REVEAL && !read_reveal_key(ev)) {
			c->input_due_ms = now_ms() + 20; /* its key is not there yet */
			break;
		}
		c->input_next++;
		if (ev->kind == INPUT_DELAY) {
			/* A `delay` is the batch boundary: everything before it goes out
			 * now, so the shim sees the pause the script asked for. */
			flush_seat_batch(c);
			c->input_due_ms = now_ms() + ev->delay_ms;
			continue;
		}
		send_seat_event(c, ev);
	}
	flush_seat_batch(c);
	if (c->input_next >= c->input_len) {
		trace("EV input_done sends=%llu", (unsigned long long)c->seat_sends);
	}
}

/* ---- request handling ------------------------------------------------ */

/* conventions 3.1: client ids are strictly increasing, never reused, and
 * inside [2, 0xfeffffff]. */
static void allocate_id(struct core *c, uint32_t id, const char *what) {
	if (id <= c->watermark || id > 0xfeffffffu) {
		fail(c, "invalid_object: %s id %u violates the watermark rule (watermark %u)",
			what, id, c->watermark);
		return;
	}
	c->watermark = id;
}

static void handle_create_surface(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_session_req_create_surface_t req;
	vitrin_decode_status_t st =
		vitrin_shim_session_req_create_surface_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "create_surface decode: %s", vitrin_decode_status_string(st));
		return;
	}
	allocate_id(c, req.surface, "create_surface");
	c->surface_created = true;
	c->surface_id = req.surface;
	trace("EV create_surface id=%u", req.surface);
}

static void handle_get_seat(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_session_req_get_seat_t req;
	vitrin_decode_status_t st =
		vitrin_shim_session_req_get_seat_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "get_seat decode: %s", vitrin_decode_status_string(st));
		return;
	}
	if (c->seat_created) {
		fail(c, "already_initialized: a second get_seat on the session");
		return;
	}
	allocate_id(c, req.seat, "get_seat");
	c->seat_created = true;
	c->seat_id = req.seat;
	trace("EV get_seat id=%u", req.seat);
}

/* `vitrin_shim_session.idle_inhibit` (D-042, issue #306).
 *
 * TWO OF THE CHECKS BELOW MATCH THE REAL CORE AND FOUR ARE DELIBERATELY
 * STRICTER THAN IT. Which is which is written down rather than left to a reader,
 * because a mock that claims parity it does not have turns "this shim is
 * conformant" into "this shim satisfies this file".
 *
 * MATCHING: `crates/vitrin-core/src/shim.rs` answers a surface id this
 * connection never minted with fatal `invalid_object`, and the generated decoder
 * answers an out-of-range `state` with fatal `invalid_argument`. Both present as
 * a named FAIL line here and as log-and-close there.
 *
 * STRICTER, ON PURPOSE, AND IT FOLLOWS THAT A CONFORMANT SHIM CAN PASS `vitrind`
 * AND FAIL THIS FILE:
 *
 *  - A `held` carrying a NULL surface. The IDL's MUST forbids it, but the IDL
 *    also now specifies what a peer does with it — record it, hold nothing
 *    extra, raise NO error — and the real core does exactly that
 *    (`crates/vitrin-core/src/backend/blank.rs`, `held: BTreeMap<RealmId,
 *    Option<u32>>`). This file fails it instead, because a shim under test that
 *    forgets to name its surface has a bug the real core is specified to swallow
 *    and no other instrument would ever see.
 *  - A `held` while already holding, or a `released` with nothing held. The wire
 *    promises idempotence in both directions, so the real core folds these in
 *    silently and by design. They still mean the shim is relaying LEVELS instead
 *    of EDGES, which is a real defect, and only a peer that counts can see it.
 *  - A `released` DECORATED with a non-null surface. The real core ignores the
 *    field in the released case rather than letting a decorated withdrawal mean
 *    something else by it (`blank.rs`, and the IDL says so normatively), so a
 *    shim that names its surface on the way out is conformant. This file fails
 *    it, because relaying a surface on a withdrawal is a sign the shim is
 *    reporting state it does not have. */
static void handle_idle_inhibit(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_session_req_idle_inhibit_t req;
	vitrin_decode_status_t st =
		vitrin_shim_session_req_idle_inhibit_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "idle_inhibit decode: %s", vitrin_decode_status_string(st));
		return;
	}
	if (req.state == VITRIN_SHIM_SESSION_IDLE_INHIBIT_STATE_HELD) {
		if (req.surface == 0u) {
			fail(c, "idle_inhibit: held with a null surface");
			return;
		}
		if (!c->surface_created || req.surface != c->surface_id) {
			fail(c, "invalid_object: idle_inhibit names surface %u, which this "
				"connection never minted", req.surface);
			return;
		}
		if (c->idle_held) {
			fail(c, "idle_inhibit: a second `held` with no `released` between -- the "
				"shim must relay EDGES of its inhibitor count, not levels");
			return;
		}
		c->idle_held = true;
	} else {
		if (req.surface != 0u) {
			fail(c, "idle_inhibit: released must carry a null surface, got %u",
				req.surface);
			return;
		}
		if (!c->idle_held) {
			fail(c, "idle_inhibit: a `released` with nothing held");
			return;
		}
		c->idle_held = false;
	}
	c->idle_edges++;
	trace("EV idle_inhibit state=%s surface=%u",
		c->idle_held ? "held" : "released", req.surface);
}

static void handle_attach(struct core *c, const uint8_t *f, size_t len, int fd) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_attach_t req;
	vitrin_decode_status_t st =
		vitrin_shim_surface_req_attach_decode(f, len, fd, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "attach decode: %s", vitrin_decode_status_string(st));
		if (fd >= 0) {
			close(fd);
		}
		return;
	}

	/* Geometry first, exactly as the core orders it. */
	if (req.width == 0 || req.height == 0) {
		fail(c, "invalid_buffer: zero dimension %ux%u", req.width, req.height);
	}
	if ((uint64_t)req.stride < (uint64_t)req.width * 4) {
		fail(c, "invalid_buffer: stride %u below width*4 = %llu",
			req.stride, (unsigned long long)req.width * 4);
	}
	/* The fd must be shmem-backed. F_GET_SEALS is implemented by the kernel
	 * only for memfd/tmpfs/hugetlb, entirely in-kernel, so it cannot be
	 * faked and (unlike fstat) cannot block on hostile filesystem I/O. */
	int seals = fcntl(fd, F_GET_SEALS);
	if (seals < 0) {
		fail(c, "invalid_buffer: kind=shm fd is not memfd/shmem-backed (F_GET_SEALS: %s)",
			strerror(errno));
		seals = 0;
	}
	struct stat sb;
	off_t fd_size = 0;
	if (fstat(fd, &sb) == 0) {
		fd_size = sb.st_size;
	}
	uint64_t required = (uint64_t)req.stride * req.height;
	if ((uint64_t)fd_size < required) {
		fail(c, "invalid_buffer: fd size %lld below stride*height = %llu",
			(long long)fd_size, (unsigned long long)required);
	}
	if (req.kind != VITRIN_SHIM_SURFACE_KIND_SHM) {
		fail(c, "version-0 attach must be kind=shm (D3), got %u", (unsigned)req.kind);
	}

	/* Supersede: a replaced pending attach is released promptly, unused. */
	if (c->pending.present) {
		close(c->pending.fd);
		send_buffer_done(c, c->pending.buffer_id, VITRIN_SHIM_SURFACE_BUFFER_STATUS_RELEASED);
		c->pending.present = false;
	}

	c->ever_attached = true;
	c->pending.present = true;
	c->pending.buffer_id = req.buffer_id;
	c->pending.fd = fd;
	c->pending.kind = (uint32_t)req.kind;
	c->pending.format = (uint32_t)req.format;
	c->pending.width = req.width;
	c->pending.height = req.height;
	c->pending.stride = req.stride;

	trace("EV attach buffer_id=%u kind=%u format=0x%08x w=%u h=%u stride=%u fd_size=%lld seals=0x%x",
		req.buffer_id, (unsigned)req.kind, (unsigned)req.format, req.width,
		req.height, req.stride, (long long)fd_size, (unsigned)seals);
}

static void handle_damage(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_damage_t req;
	vitrin_decode_status_t st = vitrin_shim_surface_req_damage_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "damage decode: %s", vitrin_decode_status_string(st));
		return;
	}
	if (!c->ever_attached) {
		fail(c, "bad_order: damage against a never-attached surface");
		return;
	}
	if (c->damage_len < MAX_PENDING_DAMAGE) {
		c->damage[c->damage_len].x = req.x;
		c->damage[c->damage_len].y = req.y;
		c->damage[c->damage_len].w = req.width;
		c->damage[c->damage_len].h = req.height;
		c->damage_len++;
	}
	trace("EV damage x=%d y=%d w=%d h=%d", req.x, req.y, req.width, req.height);
}

/* Dominant-colour histogram: 4 bits per channel, so 4096 buckets.
 *
 * The M1.2 verification is "Firefox smoke (local page rendering a known solid
 * color, assert dominant color)" (plan section 5), and this is what makes
 * that assertion mechanical without an image codec in a test binary that
 * links only libc. Four bits per channel rather than eight for two reasons:
 * 8-bit buckets are a 16 MiB array, and a browser does not paint a "solid"
 * colour solid -- subpixel antialiasing, colour management and compositing
 * all smear a flat #0000ff across neighbouring values. Quantising to the top
 * nibble collapses that smear into one bucket while still separating any two
 * colours a test would sensibly pick.
 *
 * The bucket is reported EXPANDED (nibble n -> byte n*0x11), so a page
 * painted in a colour whose channels are multiples of 0x11 -- which is what
 * the test pages use -- round-trips to exactly the value the CSS asked for,
 * and the assertion in the shell script is a plain string compare against
 * the colour in the HTML. */
#define HIST_BUCKETS 4096

/* The copy-in: pread rows bounded by the validated geometry, never a
 * mapping, so an fd that lied since attach is a clean short read rather
 * than SIGBUS. FNV-1a over the copied bytes gives the shell script a
 * content fingerprint without an image codec anywhere, and the histogram
 * gives it the dominant colour on the same pass over the same pixels. */
static uint64_t copy_in_digest(struct core *c, uint64_t *out_bytes,
		uint32_t *out_dominant, unsigned *out_dominant_pct) {
	uint64_t hash = 1469598103934665603ull;
	size_t row_bytes = (size_t)c->pending.width * 4;
	uint8_t *row = malloc(row_bytes);
	uint32_t *hist = calloc(HIST_BUCKETS, sizeof(*hist));
	if (row == NULL || hist == NULL) {
		fail(c, "out of memory in copy-in");
		free(row);
		free(hist);
		return 0;
	}
	/* Opened before the row loop so the dump costs one pass, not two: the
	 * rows are already being read here under validated geometry, and reading
	 * the fd a second time would be reading a buffer the shim may by then
	 * have been told it can reuse. NULL means "not dumping this frame",
	 * which is every frame but at most one. */
	FILE *dump = NULL;
	if (c->dump_path != NULL && c->commits == c->dump_at) {
		dump = fopen(c->dump_path, "wb");
		if (dump == NULL) {
			trace("EV dump_failed path=%s errno=%d", c->dump_path, errno);
		} else {
			fprintf(dump, "P6\n%u %u\n255\n", c->pending.width, c->pending.height);
		}
	}

	uint64_t total = 0;
	uint64_t pixels = 0;
	for (uint32_t y = 0; y < c->pending.height; y++) {
		size_t got = 0;
		while (got < row_bytes) {
			ssize_t n = pread(c->pending.fd, row + got, row_bytes - got,
				(off_t)((uint64_t)y * c->pending.stride + got));
			if (n <= 0) {
				fail(c, "invalid_buffer: copy-in short read at row %u", y);
				free(row);
				free(hist);
				return 0;
			}
			got += (size_t)n;
		}
		for (size_t i = 0; i < row_bytes; i++) {
			hash ^= row[i];
			hash *= 1099511628211ull;
		}
		/* Both version-1 formats are 32 bits little-endian with the same
		 * channel order in memory -- byte 0 blue, byte 1 green, byte 2 red --
		 * so XRGB8888 and ARGB8888 are read identically here and only the
		 * ignored fourth byte differs. */
		for (size_t i = 0; i + 3 < row_bytes; i += 4) {
			unsigned b = row[i] >> 4, g = row[i + 1] >> 4, r = row[i + 2] >> 4;
			hist[(r << 8) | (g << 4) | b]++;
			pixels++;
		}
		/* Same memory-order note as the histogram above: byte 0 is blue,
		 * byte 2 is red, and PPM wants R,G,B -- so this is a swap, not a
		 * copy. The fourth byte is ignored under both v1 formats. */
		if (dump != NULL) {
			for (size_t i = 0; i + 3 < row_bytes; i += 4) {
				fputc(row[i + 2], dump);
				fputc(row[i + 1], dump);
				fputc(row[i], dump);
			}
		}
		total += row_bytes;
	}
	if (dump != NULL) {
		bool ok = ferror(dump) == 0;
		if (fclose(dump) != 0 || !ok) {
			trace("EV dump_failed path=%s (write error)", c->dump_path);
		} else {
			trace("EV dump_written path=%s commit=%llu %ux%u",
				c->dump_path, (unsigned long long)c->commits,
				c->pending.width, c->pending.height);
		}
	}
	free(row);

	uint32_t best = 0, best_count = 0;
	for (uint32_t i = 0; i < HIST_BUCKETS; i++) {
		if (hist[i] > best_count) {
			best_count = hist[i];
			best = i;
		}
	}
	free(hist);
	*out_dominant = (uint32_t)(((best >> 8) & 0xf) * 0x11) << 16 |
		(uint32_t)(((best >> 4) & 0xf) * 0x11) << 8 |
		(uint32_t)((best & 0xf) * 0x11);
	*out_dominant_pct = pixels > 0 ? (unsigned)((uint64_t)best_count * 100 / pixels) : 0;
	*out_bytes = total;
	return hash;
}

/* request_rows (P2.5.7): every --ask-rows, in the order given. */
static void send_row_asks(struct core *c) {
	for (int i = 0; i < c->n_asks; i++) {
		if (c->n_rows_open == (int)(sizeof(c->rows_open) / sizeof(c->rows_open[0]))) {
			fail(c, "--ask-rows: too many asks unanswered");
			return;
		}
		uint8_t buf[1024];
		vitrin_shim_surface_evt_request_rows_t ev = {
			.serial = ++c->rows_serial,
			.source_key = {.len = (uint32_t)strlen(c->asks[i].key),
				.data = (const uint8_t *)c->asks[i].key},
			.first = c->asks[i].first,
			.count = c->asks[i].count,
		};
		int32_t n = vitrin_shim_surface_evt_request_rows_encode(&ev, c->surface_id, buf,
			sizeof(buf));
		if (n < 0 || !core_send(c, buf, (size_t)n)) {
			fail(c, "cannot send request_rows");
			return;
		}
		c->rows_open[c->n_rows_open++] = ev.serial;
		trace("EV request_rows serial=%u key=%s first=%u count=%u", ev.serial,
			c->asks[i].key, ev.first, ev.count);
	}
}

/* The answer to `serial` arrived: false, with a FAIL, if none is owed. */
static bool rows_answered(struct core *c, const char *req, uint32_t serial) {
	for (int i = 0; i < c->n_rows_open; i++) {
		if (c->rows_open[i] == serial) {
			c->rows_open[i] = c->rows_open[--c->n_rows_open];
			return true;
		}
	}
	fail(c, "bad_order: %s for serial=%u, which names no unanswered request_rows", req, serial);
	return false;
}

static void handle_commit(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_commit_t req;
	vitrin_decode_status_t st = vitrin_shim_surface_req_commit_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "commit decode: %s", vitrin_decode_status_string(st));
		return;
	}
	if (!c->ever_attached) {
		fail(c, "bad_order: commit against a never-attached surface");
		return;
	}

	uint64_t area = 0;
	for (int i = 0; i < c->damage_len; i++) {
		if (c->damage[i].w > 0 && c->damage[i].h > 0) {
			area += (uint64_t)c->damage[i].w * (uint64_t)c->damage[i].h;
		}
	}
	c->last_damage_area = area;
	c->last_damage_rects = c->damage_len;

	uint64_t digest = 0, bytes = 0;
	uint32_t committed_id = 0;
	uint64_t surface_area = 0;
	uint32_t dominant = 0;
	unsigned dominant_pct = 0;
	if (c->pending.present) {
		digest = copy_in_digest(c, &bytes, &dominant, &dominant_pct);
		committed_id = c->pending.buffer_id;
		surface_area = (uint64_t)c->pending.width * c->pending.height;

		/* Release the previous retained buffer first, preserving attach
		 * order along the release chain (the core's own rule). */
		if (c->defer_release && c->retained_id != 0) {
			close(c->retained_fd);
			send_buffer_done(c, c->retained_id,
				VITRIN_SHIM_SURFACE_BUFFER_STATUS_RELEASED);
			c->retained_id = 0;
			c->retained_fd = -1;
		}
		if (c->defer_release) {
			c->retained_id = c->pending.buffer_id;
			c->retained_fd = c->pending.fd;
		} else {
			close(c->pending.fd);
			send_buffer_done(c, c->pending.buffer_id,
				VITRIN_SHIM_SURFACE_BUFFER_STATUS_RELEASED);
		}
		c->pending.present = false;
	}

	c->commits++;
	c->inflight++;
	if (c->inflight > c->max_inflight) {
		c->max_inflight = c->inflight;
	}
	trace("EV commit n=%llu buffer_id=%u rects=%d damage_area=%llu surface_area=%llu "
		"bytes=%llu digest=%016llx dominant=%06x dominant_pct=%u inflight=%d described=%d",
		(unsigned long long)c->commits, committed_id, c->damage_len,
		(unsigned long long)area, (unsigned long long)surface_area,
		(unsigned long long)bytes, (unsigned long long)digest,
		dominant, dominant_pct, c->inflight, c->next_described);

	c->damage_len = 0;
	c->next_described = false;
	if (c->tree_latching) {
		c->tree_latching = false;
		send_row_asks(c);
	}

	/* Exactly one frame_done owed per commit, sent after `frame_delay_ms`
	 * so a deliberately slow core is expressible. */
	if (c->frame_delay_ms <= 0) {
		send_frame_done(c);
	} else {
		c->frame_due = true;
		clock_gettime(CLOCK_MONOTONIC, &c->frame_at);
		c->frame_at.tv_sec += c->frame_delay_ms / 1000;
		c->frame_at.tv_nsec += (long)(c->frame_delay_ms % 1000) * 1000000L;
		if (c->frame_at.tv_nsec >= 1000000000L) {
			c->frame_at.tv_sec++;
			c->frame_at.tv_nsec -= 1000000000L;
		}
	}
}

/* FNV-1a 64 of the first `size` bytes of `fd`: the digest the shim's ledger
 * prints for every tree it relays (ledger.h, `semantic-tree`), so a test can
 * match a tree an app set to the bytes that reached the core without either
 * side shipping the bytes. 0 when the fd cannot be read to the end, which no
 * real tree hashes to in any test here. */
static uint64_t tree_digest(int fd, uint32_t size) {
	uint64_t h = 0xcbf29ce484222325ull;
	uint8_t buf[65536];
	uint32_t at = 0;
	while (at < size) {
		size_t want = size - at < sizeof(buf) ? size - at : sizeof(buf);
		ssize_t n = pread(fd, buf, want, (off_t)at);
		if (n <= 0) {
			return 0;
		}
		for (ssize_t i = 0; i < n; i++) {
			h ^= buf[i];
			h *= 0x100000001b3ull;
		}
		at += (uint32_t)n;
	}
	return h;
}

/* --tree-out: replaced whole, so a reader never sees half of one. */
static void write_tree(struct core *c, int fd, size_t size) {
	char tmp[4096];
	uint8_t *data = mmap(NULL, size, PROT_READ, MAP_SHARED, fd, 0);
	FILE *out = NULL;
	if (data != MAP_FAILED &&
			snprintf(tmp, sizeof(tmp), "%s.tmp", c->tree_out) < (int)sizeof(tmp)) {
		out = fopen(tmp, "wb");
	}
	bool ok = out != NULL && fwrite(data, 1, size, out) == size;
	if (out != NULL && fclose(out) != 0) {
		ok = false;
	}
	if (!ok || rename(tmp, c->tree_out) != 0) {
		fail(c, "--tree-out: cannot write %s", c->tree_out);
	}
	if (data != MAP_FAILED) {
		munmap(data, size);
	}
}

/* The envelope of a payload, which push_tree and push_rows share: a memfd
 * sealed against change, as long as its size, within 16 MiB, and canonical_v1
 * by its header. True, with its node count, or a named FAIL. */
static bool payload_ok(struct core *c, const char *req, int fd, uint32_t size, uint32_t *nodes) {
	int seals = fcntl(fd, F_GET_SEALS);
	int need = F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
	struct stat sb;
	uint8_t head[16] = {0};
	if (seals < 0 || (seals & need) != need) {
		fail(c, "invalid_tree: %s: the memfd is not sealed (seals=%#x)", req, seals);
	} else if (fstat(fd, &sb) != 0 || (uint64_t)sb.st_size < size) {
		fail(c, "invalid_tree: %s: the memfd is shorter than size=%u", req, size);
	} else if (size > 16u * 1024u * 1024u) {
		fail(c, "invalid_tree: %s: size=%u is over the 16 MiB bound", req, size);
	} else if (size < 16 || pread(fd, head, 16, 0) != 16 || memcmp(head, "VTRE", 4) != 0) {
		fail(c, "%s: the payload is not canonical_v1 (no VTRE header)", req);
	} else {
		*nodes = (uint32_t)head[8] | (uint32_t)head[9] << 8 | (uint32_t)head[10] << 16 |
			(uint32_t)head[11] << 24;
		return true;
	}
	return false;
}

/* push_tree (P2.1.5): the shim stages its semantic tree. The mock checks
 * the envelope push_tree's IDL makes the log-and-close condition
 * invalid_tree -- sealed, long enough, within 16 MiB, a strictly increasing
 * serial -- plus the payload's magic, and traces it. It stores nothing:
 * storing and serving trees is the real core's (P2.1.6). */
static void handle_push_tree(struct core *c, const uint8_t *f, size_t len, int fd) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_push_tree_t req;
	vitrin_decode_status_t st = vitrin_shim_surface_req_push_tree_decode(f, len, fd, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		if (fd >= 0) {
			close(fd);
		}
		fail(c, "push_tree decode: %s", vitrin_decode_status_string(st));
		return;
	}
	uint32_t nodes = 0;
	if (req.version <= c->tree_version) {
		fail(c, "invalid_tree: version=%u does not increase (last %u)", req.version,
			c->tree_version);
	} else if (payload_ok(c, "push_tree", fd, req.size, &nodes)) {
		c->tree_version = req.version;
		c->trees++;
		c->tree_latching = nodes > 0;
		const char *source = c->next_tree_source == VITRIN_SHIM_SURFACE_TREE_SOURCE_NATIVE ?
			"native" : c->next_tree_source == VITRIN_SHIM_SURFACE_TREE_SOURCE_BRIDGE ?
			"bridge" : "none";
		trace("EV push_tree version=%u size=%u source=%s nodes=%u digest=%016llx",
			req.version, req.size, source, nodes,
			(unsigned long long)tree_digest(fd, req.size));
		if (c->tree_out != NULL) {
			write_tree(c, fd, req.size);
		}
	}
	c->next_tree_source = 0; /* it names one push_tree (IDL) */
	close(fd);
}

/* push_rows (P2.5.7): the rows one request_rows asked for. The envelope as
 * push_tree's, traced with the same digest. What is in it is the real core's
 * to check, as a tree's is. */
static void handle_push_rows(struct core *c, const uint8_t *f, size_t len, int fd) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_push_rows_t req;
	vitrin_decode_status_t st = vitrin_shim_surface_req_push_rows_decode(f, len, fd, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		if (fd >= 0) {
			close(fd);
		}
		fail(c, "push_rows decode: %s", vitrin_decode_status_string(st));
		return;
	}
	uint32_t nodes = 0;
	if (rows_answered(c, "push_rows", req.serial) &&
			payload_ok(c, "push_rows", fd, req.size, &nodes)) {
		trace("EV push_rows serial=%u size=%u nodes=%u digest=%016llx", req.serial, req.size,
			nodes, (unsigned long long)tree_digest(fd, req.size));
	}
	close(fd);
}

static void handle_decline_rows(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_decline_rows_t req;
	vitrin_decode_status_t st =
		vitrin_shim_surface_req_decline_rows_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "decline_rows decode: %s", vitrin_decode_status_string(st));
		return;
	}
	if (rows_answered(c, "decline_rows", req.serial)) {
		trace("EV decline_rows serial=%u", req.serial);
	}
	if (c->ask_again) {
		c->ask_again = false;
		send_row_asks(c);
	}
}

/* set_tree_source (P2.5.5): the producer of the next push_tree. Traced, and
 * kept for that push's own trace line. */
static void handle_set_tree_source(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_set_tree_source_t req;
	vitrin_decode_status_t st =
		vitrin_shim_surface_req_set_tree_source_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "set_tree_source decode: %s", vitrin_decode_status_string(st));
		return;
	}
	c->next_tree_source = (uint32_t)req.source;
	trace("EV set_tree_source source=%u", (unsigned)req.source);
}

/* mark_described (GHSA-mfwp-6fhv-hw52): traced here and on the commit it is
 * latched by, so a test can say which commits the shim vouched for. */
static void handle_mark_described(struct core *c, const uint8_t *f, size_t len) {
	uint32_t oid = 0;
	vitrin_shim_surface_req_mark_described_t req;
	vitrin_decode_status_t st =
		vitrin_shim_surface_req_mark_described_decode(f, len, -1, &oid, &req);
	if (st != VITRIN_DECODE_OK) {
		fail(c, "mark_described decode: %s", vitrin_decode_status_string(st));
		return;
	}
	c->next_described = true;
	trace("EV mark_described");
}

static void dispatch(struct core *c, const uint8_t *f, size_t len, int fd) {
	vitrin_frame_header_t hdr;
	if (vitrin_frame_header_decode(f, len, &hdr) != VITRIN_DECODE_OK) {
		fail(c, "undecodable header");
		return;
	}
	if (hdr.object_id == 1) {
		if (hdr.opcode == VITRIN_SHIM_SESSION_REQ_CREATE_SURFACE_OPCODE) {
			handle_create_surface(c, f, len);
		} else if (hdr.opcode == VITRIN_SHIM_SESSION_REQ_GET_SEAT_OPCODE) {
			handle_get_seat(c, f, len);
		} else if (hdr.opcode == VITRIN_SHIM_SESSION_REQ_IDLE_INHIBIT_OPCODE) {
			handle_idle_inhibit(c, f, len);
		} else {
			fail(c, "unknown session opcode %u", hdr.opcode);
		}
		if (fd >= 0) {
			close(fd);
			fail(c, "fd_violation: session request carried an fd");
		}
		return;
	}
	if (c->surface_created && hdr.object_id == c->surface_id) {
		if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_ATTACH_OPCODE) {
			handle_attach(c, f, len, fd);
			return; /* attach owns the fd */
		}
		if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_PUSH_TREE_OPCODE) {
			handle_push_tree(c, f, len, fd);
			return; /* push_tree owns the fd */
		}
		if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_PUSH_ROWS_OPCODE) {
			handle_push_rows(c, f, len, fd);
			return; /* and so does push_rows */
		}
		if (fd >= 0) {
			close(fd);
			fail(c, "fd_violation: non-attach surface request carried an fd");
			return;
		}
		if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_DAMAGE_OPCODE) {
			handle_damage(c, f, len);
		} else if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_COMMIT_OPCODE) {
			handle_commit(c, f, len);
		} else if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_SET_TREE_SOURCE_OPCODE) {
			handle_set_tree_source(c, f, len);
		} else if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_MARK_DESCRIBED_OPCODE) {
			handle_mark_described(c, f, len);
		} else if (hdr.opcode == VITRIN_SHIM_SURFACE_REQ_DECLINE_ROWS_OPCODE) {
			handle_decline_rows(c, f, len);
		} else {
			fail(c, "unknown surface opcode %u", hdr.opcode);
		}
		return;
	}
	if (fd >= 0) {
		close(fd);
	}
	fail(c, "invalid_object: request for unknown object %u", hdr.object_id);
}

/* ---- receive --------------------------------------------------------- */

/* Returns 1 on progress, 0 on EOF, -1 on error. Positional fd matching: the
 * fd delivered by a recvmsg belongs to the first frame in that batch that
 * declares one, which is exactly what the real transport enforces. */
static int core_fill(struct core *c) {
	union {
		struct cmsghdr align;
		char buf[CMSG_SPACE(sizeof(int) * 4)];
	} control;
	memset(&control, 0, sizeof(control));
	struct iovec iov = {
		.iov_base = c->rx + c->rx_len,
		.iov_len = sizeof(c->rx) - c->rx_len,
	};
	struct msghdr msg = {
		.msg_iov = &iov,
		.msg_iovlen = 1,
		.msg_control = control.buf,
		.msg_controllen = sizeof(control.buf),
	};
	ssize_t n;
	do {
		n = recvmsg(c->fd, &msg, MSG_CMSG_CLOEXEC);
	} while (n < 0 && errno == EINTR);
	if (n < 0) {
		return (errno == EAGAIN || errno == EWOULDBLOCK) ? 1 : -1;
	}
	if (n == 0) {
		return 0;
	}

	int fds[8];
	int nfds = 0;
	for (struct cmsghdr *cm = CMSG_FIRSTHDR(&msg); cm != NULL; cm = CMSG_NXTHDR(&msg, cm)) {
		if (cm->cmsg_level != SOL_SOCKET || cm->cmsg_type != SCM_RIGHTS) {
			continue;
		}
		size_t payload = cm->cmsg_len - CMSG_LEN(0);
		for (size_t off = 0; off + sizeof(int) <= payload && nfds < 8; off += sizeof(int)) {
			memcpy(&fds[nfds++], (char *)CMSG_DATA(cm) + off, sizeof(int));
		}
	}
	c->rx_len += (size_t)n;

	size_t pos = 0;
	int fd_next = 0;
	while (c->rx_len - pos >= VITRIN_HEADER_LEN) {
		vitrin_frame_header_t hdr;
		if (vitrin_frame_header_decode(c->rx + pos, c->rx_len - pos, &hdr) != VITRIN_DECODE_OK) {
			fail(c, "undecodable header");
			return -1;
		}
		if (hdr.size < VITRIN_HEADER_LEN) {
			fail(c, "oversized: frame size %u below the 8-byte header minimum", hdr.size);
			return -1;
		}
		if (c->rx_len - pos < hdr.size) {
			break;
		}
		int fd = -1;
		if (hdr.fd_count == 1) {
			if (fd_next < nfds) {
				fd = fds[fd_next++];
			} else {
				fail(c, "fd_violation: frame declares an fd but none was delivered");
			}
		}
		dispatch(c, c->rx + pos, hdr.size, fd);
		pos += hdr.size;
	}
	if (fd_next < nfds) {
		fail(c, "fd_violation: %d fd(s) delivered that no frame claimed", nfds - fd_next);
		while (fd_next < nfds) {
			close(fds[fd_next++]);
		}
	}
	memmove(c->rx, c->rx + pos, c->rx_len - pos);
	c->rx_len -= pos;
	return 1;
}

/* ---- spawn ----------------------------------------------------------- */

/* The P1.5.2 spawn contract, reproduced exactly: the shim's socketpair end
 * lands on fd 3 with FD_CLOEXEC CLEARED (dup2 clears it on the new
 * descriptor), announced by nothing -- no environment variable, no argv. */
static pid_t spawn_shim(int shim_end, char **argv) {
	pid_t pid = fork();
	if (pid != 0) {
		return pid;
	}
	if (shim_end != CORE_FD) {
		if (dup2(shim_end, CORE_FD) < 0) {
			_exit(127);
		}
		close(shim_end);
	} else {
		int fl = fcntl(CORE_FD, F_GETFD);
		if (fl < 0 || fcntl(CORE_FD, F_SETFD, fl & ~FD_CLOEXEC) < 0) {
			_exit(127);
		}
	}
	execv(argv[0], argv);
	_exit(127);
}

static void usage(void) {
	fprintf(stderr,
		"usage: mock-core [--realm NAME] [--size WxH] [--frames N] [--run-ms MS]\n"
		"                 [--frame-delay MS] [--defer-release]\n"
		"                 [--input SCRIPT] [--input-after-commits N]\n"
		"                 [--dump-frame N:PATH] [--tree-out PATH]\n"
		"                 [--ask-rows HEXKEY:FIRST:COUNT]... [--ask-again]\n"
		"                 [--designate PATH] [--designate-after-ms MS]\n"
		"                 [--designate-count N] [--designate-interval-ms MS]\n"
		"                 [--designate-mode read|read_write]\n"
		"                 [--designate-kind file|dir]\n"
		"                 [--designate-when-exists PATH]...\n"
		"                 [--designate-paced-by OUT] [--designate-max-unread N]\n"
		"                 [--smuggle-fd]\n"
		"                 -- SHIM_ARGV...\n");
	exit(2);
}

int main(int argc, char **argv) {
	const char *realm = "realm-0";
	const char *designate_path = NULL;
	int designate_after_ms = 500;
	uint64_t designate_count = 1;
	int designate_interval_ms = 0;
	vitrin_powerbox_mode_t designate_mode = VITRIN_POWERBOX_MODE_READ;
	vitrin_powerbox_kind_t designate_kind = VITRIN_POWERBOX_KIND_FILE;
	const char *designate_trigger[MAX_DESIGNATION_TRIGGERS];
	int designate_triggers = 0;
	const char *designate_paced_by = NULL;
	uint64_t designate_max_unread = 1;
	bool smuggle_fd = false;
	uint32_t width = 800, height = 600;
	uint64_t want_frames = 0;
	int run_ms = 10000;
	int frame_delay = 0;
	bool defer_release = false;
	const char *input_script = NULL;
	uint64_t input_after_commits = 3;
	const char *dump_path = NULL;
	uint64_t dump_at = 0;
	int shim_argi = 0;

	for (int i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--realm") == 0 && i + 1 < argc) {
			realm = argv[++i];
		} else if (strcmp(argv[i], "--size") == 0 && i + 1 < argc) {
			if (sscanf(argv[++i], "%ux%u", &width, &height) != 2) {
				usage();
			}
		} else if (strcmp(argv[i], "--frames") == 0 && i + 1 < argc) {
			want_frames = strtoull(argv[++i], NULL, 10);
		} else if (strcmp(argv[i], "--run-ms") == 0 && i + 1 < argc) {
			run_ms = atoi(argv[++i]);
		} else if (strcmp(argv[i], "--frame-delay") == 0 && i + 1 < argc) {
			frame_delay = atoi(argv[++i]);
		} else if (strcmp(argv[i], "--defer-release") == 0) {
			defer_release = true;
		} else if (strcmp(argv[i], "--input") == 0 && i + 1 < argc) {
			input_script = argv[++i];
		} else if (strcmp(argv[i], "--input-after-commits") == 0 && i + 1 < argc) {
			input_after_commits = strtoull(argv[++i], NULL, 10);
		} else if (strcmp(argv[i], "--designate") == 0 && i + 1 < argc) {
			designate_path = argv[++i];
		} else if (strcmp(argv[i], "--designate-after-ms") == 0 && i + 1 < argc) {
			designate_after_ms = atoi(argv[++i]);
		} else if (strcmp(argv[i], "--designate-count") == 0 && i + 1 < argc) {
			designate_count = strtoull(argv[++i], NULL, 10);
		} else if (strcmp(argv[i], "--designate-interval-ms") == 0 && i + 1 < argc) {
			designate_interval_ms = atoi(argv[++i]);
		} else if (strcmp(argv[i], "--designate-mode") == 0 && i + 1 < argc) {
			const char *m = argv[++i];
			if (strcmp(m, "read") == 0) {
				designate_mode = VITRIN_POWERBOX_MODE_READ;
			} else if (strcmp(m, "read_write") == 0) {
				designate_mode = VITRIN_POWERBOX_MODE_READ_WRITE;
			} else {
				fprintf(stderr, "mock-core: --designate-mode wants read|read_write\n");
				usage();
			}
		} else if (strcmp(argv[i], "--designate-kind") == 0 && i + 1 < argc) {
			const char *k = argv[++i];
			if (strcmp(k, "file") == 0) {
				designate_kind = VITRIN_POWERBOX_KIND_FILE;
			} else if (strcmp(k, "dir") == 0) {
				designate_kind = VITRIN_POWERBOX_KIND_DIRECTORY;
			} else {
				fprintf(stderr, "mock-core: --designate-kind wants file|dir\n");
				usage();
			}
		} else if (strcmp(argv[i], "--designate-when-exists") == 0 && i + 1 < argc) {
			if (designate_triggers >= MAX_DESIGNATION_TRIGGERS) {
				fprintf(stderr, "mock-core: at most %d --designate-when-exists triggers\n",
					MAX_DESIGNATION_TRIGGERS);
				usage();
			}
			designate_trigger[designate_triggers++] = argv[++i];
		} else if (strcmp(argv[i], "--designate-paced-by") == 0 && i + 1 < argc) {
			designate_paced_by = argv[++i];
		} else if (strcmp(argv[i], "--designate-max-unread") == 0 && i + 1 < argc) {
			designate_max_unread = strtoull(argv[++i], NULL, 10);
		} else if (strcmp(argv[i], "--smuggle-fd") == 0) {
			smuggle_fd = true;
		} else if (strcmp(argv[i], "--tree-out") == 0 && i + 1 < argc) {
			g_core.tree_out = argv[++i];
		} else if (strcmp(argv[i], "--ask-again") == 0) {
			g_core.ask_again = true;
		} else if (strcmp(argv[i], "--ask-rows") == 0 && i + 1 < argc) {
			int n = g_core.n_asks;
			if (n == MAX_ROW_ASKS || sscanf(argv[++i], "%510[0-9a-f]:%u:%u",
					g_core.asks[n].key, &g_core.asks[n].first,
					&g_core.asks[n].count) != 3) {
				fprintf(stderr, "mock-core: --ask-rows wants HEXKEY:FIRST:COUNT, "
					"at most %d times\n", MAX_ROW_ASKS);
				usage();
			}
			g_core.n_asks++;
		} else if (strcmp(argv[i], "--dump-frame") == 0 && i + 1 < argc) {
			/* N:PATH -- the commit index to capture, then where to put it.
			 * Which frame matters: frame 0 of a browser is usually blank,
			 * so a caller wants to name one after the paint it cares about. */
			const char *spec = argv[++i];
			const char *colon = strchr(spec, ':');
			if (colon == NULL || colon == spec || colon[1] == '\0') {
				fprintf(stderr, "mock-core: --dump-frame wants N:PATH\n");
				usage();
			}
			dump_at = strtoull(spec, NULL, 10);
			dump_path = colon + 1;
		} else if (strcmp(argv[i], "--") == 0 && i + 1 < argc) {
			shim_argi = i + 1;
			break;
		} else {
			usage();
		}
	}
	if (shim_argi == 0) {
		usage();
	}

	signal(SIGINT, on_signal);
	signal(SIGTERM, on_signal);
	signal(SIGPIPE, SIG_IGN);

	/* Parse the script BEFORE the socketpair and the fork: a malformed
	 * script must fail the run without ever having spawned a shim, or the
	 * test would report a partial injection as a shim fault. */
	if (input_script != NULL && !load_input_script(&g_core, input_script)) {
		return 2;
	}

	/* Opened before the socketpair and the fork, for `load_input_script`'s
	 * reason: an unopenable file must fail the run without ever having spawned
	 * a shim, or the test would read its own bad argument as a shim fault.
	 * O_CLOEXEC so the descriptor the shim receives is the one SCM_RIGHTS
	 * installs, never one it inherited across execve -- which would make the
	 * acceptance script's leak census meaningless. */
	if (smuggle_fd && designate_path == NULL) {
		fprintf(stderr, "mock-core: --smuggle-fd needs --designate PATH for the "
			"descriptor it smuggles\n");
		return 2;
	}
	if (designate_count == 0 || designate_interval_ms < 0 || designate_after_ms < 0) {
		fprintf(stderr, "mock-core: --designate-count must be >= 1 and the two "
			"--designate-*-ms delays non-negative\n");
		return 2;
	}
	if (designate_max_unread == 0) {
		fprintf(stderr, "mock-core: --designate-max-unread must be >= 1\n");
		return 2;
	}
	if (designate_triggers > 0 && (uint64_t)designate_triggers > designate_count) {
		fprintf(stderr, "mock-core: more --designate-when-exists triggers (%d) than "
			"designations (%llu); a trigger gates the send of its own index\n",
			designate_triggers, (unsigned long long)designate_count);
		return 2;
	}
	/* The mode and kind are needed by the pre-fork open below, which is the
	 * same open every send performs (open_designate_subject). */
	g_core.designate_path = designate_path;
	g_core.designate_mode = designate_mode;
	g_core.designate_kind = designate_kind;
	int designate_fd = -1;
	if (designate_path != NULL) {
		designate_fd = open_designate_subject(&g_core);
		if (designate_fd < 0) {
			fprintf(stderr, "mock-core: cannot open %s to designate: %s\n",
				designate_path, strerror(errno));
			return 2;
		}
		if (!smuggle_fd) {
			/* Only --smuggle-fd sends THIS descriptor; a designation opens its
			 * own per send. Closed now rather than at exit so this process's
			 * table holds nothing on the subject while the shim's is being
			 * counted -- a reader comparing the two must not have to explain
			 * one away. */
			close(designate_fd);
			designate_fd = -1;
		}
	}

	int sv[2];
	if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, sv) != 0) {
		perror("socketpair");
		return 1;
	}

	pid_t shim = spawn_shim(sv[1], &argv[shim_argi]);
	if (shim < 0) {
		perror("fork");
		return 1;
	}
	close(sv[1]);

	struct core *c = &g_core;
	c->fd = sv[0];
	c->watermark = 1;
	c->frame_delay_ms = frame_delay;
	c->defer_release = defer_release;
	c->retained_fd = -1;
	c->pending.fd = -1;
	c->input_after_commits = input_after_commits;
	c->dump_path = dump_path;
	c->dump_at = dump_at;
	c->designate_path = designate_path;
	c->designate_fd = designate_fd;
	c->smuggle_fd = smuggle_fd;
	c->designate_count = designate_count;
	c->designate_interval_ms = designate_interval_ms;
	c->designate_after_ms = designate_after_ms;
	c->next_designation_id = MOCK_DESIGNATION_ID;
	for (int i = 0; i < designate_triggers; i++) {
		c->designate_trigger[i] = designate_trigger[i];
	}
	c->designate_triggers = designate_triggers;
	c->designate_paced_by = designate_paced_by;
	c->designate_max_unread = designate_max_unread;
	c->receipts_fd = -1;
	c->designate_at_ms = -1; /* armed below, once the run's clock exists */
	c->input_due_ms = -1; /* armed by the Nth commit, not by the clock */

	trace("EV spawned shim_pid=%d", (int)shim);

	/* The core's first message, before anything is read. */
	send_configure(c, realm, width, height);
	trace("EV configure realm=%s width=%u height=%u", realm, width, height);

	int64_t deadline = now_ms() + run_ms;
	if (designate_path != NULL && smuggle_fd) {
		/* The smuggled frame keeps P2.6.5's one fixed timer. Designations are
		 * scheduled by pump_designations, which arms the first one at the
		 * same delay -- or, with a trigger, only once the trigger exists. */
		c->designate_at_ms = now_ms() + designate_after_ms;
	}
	int exit_code = 0;
	while (!g_stop) {
		int64_t remaining = deadline - now_ms();
		if (remaining <= 0) {
			break;
		}
		/* An unfinished input script keeps the run alive: stopping on the
		 * frame count while events are still queued would silently deliver
		 * fewer than the test scripted, which is the one failure mode a
		 * stimulus generator must not have. */
		bool input_pending = c->input_next < c->input_len;
		if (want_frames > 0 && c->commits >= want_frames && !c->frame_due && !input_pending) {
			break;
		}

		/* Designations first, so a send that is already due goes out before
		 * this iteration sleeps; then the poll timeout is CLAMPED to whichever
		 * comes first of 50 ms, the run's deadline and the next send's due
		 * time. Without the clamp `--designate-interval-ms 1` would deliver
		 * one designation per 50 ms poll and a 1000-count run would take 50 s
		 * instead of one. */
		int64_t due_in = pump_designations(c);
		int timeout = remaining > 50 ? 50 : (int)remaining;
		if (due_in >= 0 && due_in < timeout) {
			timeout = (int)due_in;
		}
		struct pollfd pfd = {.fd = c->fd, .events = POLLIN};
		int pr = poll(&pfd, 1, timeout);
		if (pr < 0 && errno != EINTR) {
			perror("poll");
			exit_code = 1;
			break;
		}
		if (pr > 0) {
			int r = core_fill(c);
			if (r == 0) {
				trace("EV shim_eof");
				break;
			}
			if (r < 0) {
				exit_code = 1;
				break;
			}
		}
		if (c->smuggle_fd && c->designate_at_ms >= 0 && !c->smuggled &&
				now_ms() >= c->designate_at_ms) {
			/* `frame_done` is addressed to the surface, so the smuggling
			 * variant waits for the shim to have minted one; a designation
			 * is on the session object and needs no such wait (it is sent
			 * from pump_designations above, on its own schedule). */
			if (c->surface_created) {
				send_smuggled_fd(c);
			}
		}
		if (c->frame_due) {
			struct timespec now;
			clock_gettime(CLOCK_MONOTONIC, &now);
			if (now.tv_sec > c->frame_at.tv_sec ||
					(now.tv_sec == c->frame_at.tv_sec && now.tv_nsec >= c->frame_at.tv_nsec)) {
				c->frame_due = false;
				send_frame_done(c);
			}
		}
		pump_input(c);
	}

	trace("SUMMARY commits=%llu frame_dones=%llu buffer_dones=%llu max_inflight=%d "
		"last_damage_area=%llu last_damage_rects=%d seat_sends=%llu "
		"idle_edges=%llu idle_held=%d designated=%llu smuggled=%d failures=%d",
		(unsigned long long)c->commits, (unsigned long long)c->frame_dones,
		(unsigned long long)c->buffer_dones, c->max_inflight,
		(unsigned long long)c->last_damage_area, c->last_damage_rects,
		(unsigned long long)c->seat_sends, c->idle_edges, c->idle_held ? 1 : 0,
		(unsigned long long)c->designated, c->smuggled ? 1 : 0, c->failures);

	/* A run that asked for designations and sent fewer than that proved
	 * nothing about the rest; say so rather than letting the script assert
	 * against events that were never emitted. `designated=` is a COUNT since
	 * P2.6.7, so a short run is visible in the summary too. */
	if (c->designate_path != NULL && !c->smuggle_fd && c->designated < c->designate_count) {
		fail(c, "the run ended after %llu of %llu designations -- raise --run-ms "
		        "above --designate-after-ms plus count x interval, or create the "
		        "--designate-when-exists trigger the next send is waiting for, or "
		        "find out why the --designate-paced-by client stopped receiving",
			(unsigned long long)c->designated, (unsigned long long)c->designate_count);
	}
	if (c->smuggle_fd && !c->smuggled) {
		fail(c, "the run ended before the smuggled descriptor was sent -- raise "
		        "--run-ms above --designate-after-ms, and the shim must have "
		        "created its surface by then");
	}

	/* Hang up: socketpair EOF is how the core tells a shim to go away, and
	 * the first rung of the P1.5.3 shutdown ladder. */
	close(c->fd);
	if (c->pending.present) {
		close(c->pending.fd);
	}
	if (c->retained_fd >= 0) {
		close(c->retained_fd);
	}
	if (c->designate_fd >= 0) {
		close(c->designate_fd);
	}
	if (c->receipts_fd >= 0) {
		close(c->receipts_fd);
	}

	int status = 0;
	for (int i = 0; i < 50; i++) {
		pid_t r = waitpid(shim, &status, WNOHANG);
		if (r == shim) {
			break;
		}
		struct timespec ts = {.tv_sec = 0, .tv_nsec = 20000000L};
		nanosleep(&ts, NULL);
		if (i == 25) {
			kill(shim, SIGTERM);
		}
	}
	if (waitpid(shim, &status, WNOHANG) == 0) {
		kill(shim, SIGKILL);
		waitpid(shim, &status, 0);
	}

	if (c->failures > 0) {
		exit_code = 1;
	}
	return exit_code;
}
