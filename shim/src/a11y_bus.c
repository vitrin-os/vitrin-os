/* a11y_bus.c -- the shim's private accessibility bus (P2.1.3, issue #325).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * See a11y_bus.h for what this is and why. This file is the mechanism, in
 * five parts:
 *
 *   1. the socket: derive the path, probe the old node, bind at 0700, verify,
 *      listen -- designation.c's four resolutions, on a STREAM socket;
 *   2. the daemon: a sealed memfd configuration, a fork, and an exec of
 *      `dbus-daemon` that adopts the listener by socket activation and says
 *      it is serving by printing its address;
 *   3. the shim's connection: sd-bus, pumped by the shim's own event loop,
 *      owning `org.a11y.atspi.Registry` and `org.a11y.Bus`;
 *   4. the services those names stand for (registry, desktop, bus status);
 *   5. the app's environment, composed from the address.
 *
 * Nothing here blocks the event loop after bring-up. Bring-up itself makes
 * synchronous calls -- the daemon's ready line, the bus's Hello, the two name
 * requests -- because they happen before the app exists, with nothing else to
 * serve, and each is bounded (VITRIN_A11Y_BUS_READY_MS, sd-bus's own method
 * timeout).
 */
/* _GNU_SOURCE: memfd_create, F_ADD_SEALS, accept4-family flags. */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include VITRIN_SD_BUS_H

#include <wlr/util/log.h>

#include "a11y_bus.h"
#include "server.h"

extern char **environ;

/* The program this file execs. A compile-time absolute path -- never a $PATH
 * search, for vitrin_spawn_app's reason: the binary run is the binary named.
 * Meson's `dbus_daemon` option sets it; `/usr/bin/dbus-daemon` on every
 * distribution that ships the reference daemon, and `/usr` is mirrored into
 * every realm (crates/vitrin-realm-init's mount table, K3/K4) with execute
 * granted by the Landlock ruleset. */
#ifndef VITRIN_DBUS_DAEMON
#define VITRIN_DBUS_DAEMON "/usr/bin/dbus-daemon"
#endif

/* The AT-SPI object paths and interfaces this file serves. The spellings are
 * at-spi2-core's (atspi-constants.h); a toolkit's bridge hard-codes them. */
#define ATSPI_REGISTRY_NAME "org.a11y.atspi.Registry"
#define ATSPI_ROOT_PATH "/org/a11y/atspi/accessible/root"
#define ATSPI_NULL_PATH "/org/a11y/atspi/null"
#define ATSPI_REGISTRY_PATH "/org/a11y/atspi/registry"
#define ATSPI_IFACE_SOCKET "org.a11y.atspi.Socket"
#define ATSPI_IFACE_ACCESSIBLE "org.a11y.atspi.Accessible"
#define ATSPI_IFACE_REGISTRY "org.a11y.atspi.Registry"
#define ATSPI_IFACE_EVENT_OBJECT "org.a11y.atspi.Event.Object"
#define A11Y_BUS_NAME "org.a11y.Bus"
#define A11Y_BUS_PATH "/org/a11y/bus"
#define A11Y_IFACE_BUS "org.a11y.Bus"
#define A11Y_IFACE_STATUS "org.a11y.Status"

/* ATSPI_ROLE_DESKTOP_FRAME (atspi-constants.h). */
#define ATSPI_ROLE_DESKTOP_FRAME 14u

/* The daemon's whole configuration. What is absent is the point:
 *
 *   - no `<servicedir>` / `<standard_session_servicedirs/>`: nothing can be
 *     activated onto this bus, so no host service starts inside the realm
 *     because an app asked for its name;
 *   - no `<include>` / `<includedir>`: nothing on the host widens it;
 *   - `<listen>systemd:</listen>`: the daemon binds nothing -- it adopts the
 *     descriptor this file bound and verified (LISTEN_FDS=1);
 *   - EXTERNAL only, and no `<allow user>`: dbus-daemon then admits only its
 *     own uid, which is the realm's one uid;
 *   - `send_destination="*"` AND `receive_sender="*"`, both spelled out:
 *     with no rule on the receive side, dbus-daemon 1.14 (Ubuntu 24.04's)
 *     rejects even the REPLY to a client's own `Hello` ("Rejected receive
 *     message, 0 matched rules"), so a policy that names only sends is a bus
 *     nobody can join. session.conf grants the same with an attribute-less
 *     `<allow eavesdrop="true"/>`; this grants it without the eavesdrop;
 *   - `own="*"`: the app's toolkit owns its application id on what it takes
 *     for its session bus (GApplication will not start otherwise). The two
 *     accessibility names are the shim's by ORDER, not by policy -- see
 *     a11y_bus.h, "NAMES BEFORE THE APP";
 *   - no eavesdropping: the collector (P2.1.4) receives the signals it
 *     subscribes to by match rule, which needs none. */
static const char bus_config[] =
	"<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN\"\n"
	" \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n"
	"<busconfig>\n"
	"  <type>session</type>\n"
	"  <listen>systemd:</listen>\n"
	"  <auth>EXTERNAL</auth>\n"
	"  <policy context=\"default\">\n"
	"    <allow send_destination=\"*\"/>\n"
	"    <allow receive_sender=\"*\"/>\n"
	"    <allow own=\"*\"/>\n"
	"  </policy>\n"
	"</busconfig>\n";

/* The events the registry reports as wanted. A toolkit bridge emits an
 * AT-SPI signal only when some listener registered for it (at-spi2-atk's
 * `signal_is_needed`), and the listener on this bus is the shim: these are
 * exactly the five classes P2.1.4's collector (a11y.c) subscribes to, so a
 * bridge that has read the list sends the collector what it applies and
 * nothing else. P2.1.3 shipped the list empty, with no consumer. */
static const char *const registered_events[] = {
	"object:children-changed",
	"object:state-changed",
	"object:text-changed",
	"object:property-change",
	"object:bounds-changed",
	NULL,
};

/* ---- part 1: the socket ---------------------------------------------------- */

/* designation.c's probe, on a STREAM socket: true with `*unlink_first` set
 * when binding may proceed, false (logged) when something live answers at
 * the name or the node cannot be understood. */
static bool probe_node(const char *path, const struct sockaddr_un *addr, socklen_t addr_len,
		bool *unlink_first) {
	int probe = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
	if (probe < 0) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot create the probe socket: %s", strerror(errno));
		return false;
	}
	int rc = connect(probe, (const struct sockaddr *)addr, addr_len);
	int err = rc == 0 ? 0 : errno;
	close(probe);

	if (rc == 0 || err == EAGAIN || err == EINPROGRESS) {
		wlr_log(WLR_ERROR,
			"a11y-bus: another process is already serving %s; refusing to take "
			"its name (is a second shim running in this runtime dir?)",
			path);
		return false;
	}
	switch (err) {
	case ENOENT:
		*unlink_first = false;
		return true;
	case ECONNREFUSED:
		/* A stale node, or any non-socket inode (the kernel answers
		 * ECONNREFUSED to both); the caller's lstat tells them apart. */
		*unlink_first = true;
		return true;
	default:
		wlr_log(WLR_ERROR,
			"a11y-bus: cannot tell whether %s is stale (connect: %s); refusing "
			"to bind over it",
			path, strerror(err));
		return false;
	}
}

/* Bind the socket node at exactly 0700 and listen. Returns the listening
 * descriptor (close-on-exec, blocking -- the daemon owns it from here), or -1
 * with the reason logged. */
static int bind_socket(struct vitrin_a11y_bus *b) {
	struct sockaddr_un addr = { .sun_family = AF_UNIX };
	memcpy(addr.sun_path, b->path, strlen(b->path) + 1);
	socklen_t addr_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + strlen(b->path) + 1);

	bool unlink_first = false;
	if (!probe_node(b->path, &addr, addr_len, &unlink_first)) {
		return -1;
	}
	if (unlink_first) {
		struct stat stale;
		if (fstatat(AT_FDCWD, b->path, &stale, AT_SYMLINK_NOFOLLOW) != 0) {
			if (errno != ENOENT) {
				wlr_log(WLR_ERROR, "a11y-bus: cannot stat %s before removing it: %s",
					b->path, strerror(errno));
				return -1;
			}
			unlink_first = false;
		} else if (!S_ISSOCK(stale.st_mode)) {
			wlr_log(WLR_ERROR,
				"a11y-bus: %s exists and is not a socket (mode %07o); refusing to "
				"remove something this shim did not create",
				b->path, (unsigned)stale.st_mode);
			return -1;
		}
	}
	if (unlink_first && unlink(b->path) != 0 && errno != ENOENT) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot remove the stale node %s: %s", b->path,
			strerror(errno));
		return -1;
	}

	/* Close-on-exec from birth: the APP must never inherit the listener (it
	 * could accept its own realm's bus clients). The daemon gets it by an
	 * explicit dup2 in the child, which is the only route. */
	int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
	if (fd < 0) {
		wlr_log(WLR_ERROR, "a11y-bus: socket(AF_UNIX, SOCK_STREAM): %s", strerror(errno));
		return -1;
	}
	/* designation.c's reasoning, unchanged: the mode set on the socket before
	 * bind is the node's mode (0700 & ~umask), and no process-wide umask
	 * dance races wlroots' renderer threads. The fstatat below is what makes
	 * "asked for 0700" into "is 0700". */
	if (fchmod(fd, 0700) != 0) {
		wlr_log(WLR_ERROR, "a11y-bus: fchmod(0700) on the socket: %s", strerror(errno));
		close(fd);
		return -1;
	}
	if (bind(fd, (const struct sockaddr *)&addr, addr_len) != 0) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot bind %s: %s", b->path, strerror(errno));
		close(fd);
		return -1;
	}
	struct stat st;
	if (fstatat(AT_FDCWD, b->path, &st, AT_SYMLINK_NOFOLLOW) != 0) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot stat %s after bind: %s", b->path, strerror(errno));
		close(fd);
		return -1;
	}
	if (!S_ISSOCK(st.st_mode) || (st.st_mode & 07777) != 0700) {
		wlr_log(WLR_ERROR,
			"a11y-bus: %s is %s with mode %04o after bind; a socket at exactly "
			"0700 is required",
			b->path, S_ISSOCK(st.st_mode) ? "a socket" : "not a socket",
			(unsigned)(st.st_mode & 07777));
		close(fd);
		return -1;
	}
	if (listen(fd, SOMAXCONN) != 0) {
		wlr_log(WLR_ERROR, "a11y-bus: listen on %s: %s", b->path, strerror(errno));
		close(fd);
		return -1;
	}
	return fd;
}

/* ---- part 2: the daemon ---------------------------------------------------- */

/* The configuration, in a sealed memfd: nothing on disk for anyone to edit
 * between write and read, and nothing in the runtime directory the app can
 * see. The daemon reads it as /proc/self/fd/4 (a realm mounts /proc). */
static int config_memfd(void) {
	int fd = memfd_create("vitrin-a11y-bus.conf", MFD_CLOEXEC | MFD_ALLOW_SEALING);
	if (fd < 0) {
		wlr_log(WLR_ERROR, "a11y-bus: memfd_create: %s", strerror(errno));
		return -1;
	}
	size_t len = sizeof(bus_config) - 1;
	size_t off = 0;
	while (off < len) {
		ssize_t n = write(fd, bus_config + off, len - off);
		if (n < 0 && errno == EINTR) {
			continue;
		}
		if (n <= 0) {
			wlr_log(WLR_ERROR, "a11y-bus: writing the daemon configuration: %s",
				n < 0 ? strerror(errno) : "short write");
			close(fd);
			return -1;
		}
		off += (size_t)n;
	}
	if (fcntl(fd, F_ADD_SEALS, F_SEAL_SEAL | F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW) != 0) {
		wlr_log(WLR_ERROR, "a11y-bus: sealing the daemon configuration: %s", strerror(errno));
		close(fd);
		return -1;
	}
	return fd;
}

/* Async-signal-safe decimal formatting, for LISTEN_PID in the post-fork
 * child (snprintf is not on the async-signal-safe list). */
static void format_uint(char *out, unsigned long v) {
	char tmp[24];
	size_t n = 0;
	do {
		tmp[n++] = (char)('0' + (v % 10));
		v /= 10;
	} while (v != 0 && n < sizeof(tmp));
	for (size_t i = 0; i < n; i++) {
		out[i] = tmp[n - 1 - i];
	}
	out[n] = '\0';
}

/* Fork and exec the daemon. The child places the listener at fd 3, the
 * configuration at fd 4 and the ready pipe at fd 5 -- by way of high
 * duplicates first, because any of the three may already BE 3, 4 or 5 and a
 * `dup2` onto itself would leave its close-on-exec flag set. Every other
 * descriptor the shim holds is close-on-exec (main.c's vitrin_spawn_app
 * comment enumerates them), and fd 3 -- the core link, when there is one --
 * is replaced by the listener here, so the daemon cannot inherit the TCB's
 * channel even by accident. Its environment is exactly the three LISTEN_*
 * variables: it is told nothing about any other bus, and needs nothing else
 * (no activation, so no PATH). */
static pid_t spawn_daemon(int listen_fd, int conf_fd, int ready_w) {
	pid_t pid = fork();
	if (pid != 0) {
		return pid; /* parent, or -1 */
	}
	/* Child: async-signal-safe only, from here to execve. */
	sigset_t empty;
	sigemptyset(&empty);
	sigprocmask(SIG_SETMASK, &empty, NULL);

	int hi_listen = fcntl(listen_fd, F_DUPFD_CLOEXEC, 10);
	int hi_conf = fcntl(conf_fd, F_DUPFD_CLOEXEC, 10);
	int hi_ready = fcntl(ready_w, F_DUPFD_CLOEXEC, 10);
	if (hi_listen < 0 || hi_conf < 0 || hi_ready < 0 || dup2(hi_listen, 3) != 3 ||
			dup2(hi_conf, 4) != 4 || dup2(hi_ready, 5) != 5) {
		_exit(126);
	}

	char listen_pid[32] = "LISTEN_PID=";
	format_uint(listen_pid + sizeof("LISTEN_PID=") - 1, (unsigned long)getpid());
	char *const envp[] = {
		"LISTEN_FDS=1",
		listen_pid,
		"LISTEN_FDNAMES=" VITRIN_A11Y_BUS_SOCKET_NAME,
		NULL,
	};
	char *const argv[] = {
		"dbus-daemon",
		"--nofork",
		"--nopidfile",
		"--nosyslog",
		"--config-file=/proc/self/fd/4",
		"--print-address=5",
		NULL,
	};
	execve(VITRIN_DBUS_DAEMON, argv, envp);
	_exit(127);
}

static uint64_t now_ms(void) {
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000u + (uint64_t)ts.tv_nsec / 1000000u;
}

/* Read the daemon's one-line address from the ready pipe: the moment it is
 * serving. False on EOF (the daemon died -- its stderr, which is the shim's,
 * says why), on a read error, or when the budget runs out. */
static bool read_ready_line(int fd, char *out, size_t cap) {
	size_t len = 0;
	uint64_t deadline = now_ms() + VITRIN_A11Y_BUS_READY_MS;
	for (;;) {
		uint64_t now = now_ms();
		if (now >= deadline) {
			wlr_log(WLR_ERROR,
				"a11y-bus: %s did not report its address within %d ms",
				VITRIN_DBUS_DAEMON, VITRIN_A11Y_BUS_READY_MS);
			return false;
		}
		struct pollfd pfd = { .fd = fd, .events = POLLIN };
		int rc = poll(&pfd, 1, (int)(deadline - now));
		if (rc < 0 && errno == EINTR) {
			continue;
		}
		if (rc < 0) {
			wlr_log(WLR_ERROR, "a11y-bus: poll on the daemon's ready pipe: %s", strerror(errno));
			return false;
		}
		if (rc == 0) {
			continue; /* the deadline check above ends it */
		}
		ssize_t n = read(fd, out + len, cap - 1 - len);
		if (n < 0 && errno == EINTR) {
			continue;
		}
		if (n < 0) {
			wlr_log(WLR_ERROR, "a11y-bus: reading the daemon's address: %s", strerror(errno));
			return false;
		}
		if (n == 0) {
			wlr_log(WLR_ERROR,
				"a11y-bus: %s exited before reporting its address (see its "
				"stderr above)",
				VITRIN_DBUS_DAEMON);
			return false;
		}
		len += (size_t)n;
		out[len] = '\0';
		char *nl = strchr(out, '\n');
		if (nl != NULL) {
			*nl = '\0';
			return out[0] != '\0';
		}
		if (len == cap - 1) {
			wlr_log(WLR_ERROR, "a11y-bus: the daemon's address is longer than %zu bytes",
				cap - 1);
			return false;
		}
	}
}

/* vitrin_reap_app's ladder, for the daemon: SIGTERM (a repeat, and harmless,
 * when vitrin_a11y_bus_finish already sent one), a grace of ~2 s in 20 ms
 * polls, then SIGKILL. ECHILD means the SIGCHLD handler reaped it first. */
static void reap_daemon(struct vitrin_a11y_bus *b) {
	if (b->daemon_pid <= 0) {
		return;
	}
	pid_t pid = b->daemon_pid;
	kill(pid, SIGTERM);
	bool reaped = false;
	for (int i = 0; i < 100; i++) {
		pid_t r = waitpid(pid, NULL, WNOHANG);
		if (r == pid) {
			reaped = true;
			break;
		}
		if (r < 0 && errno != EINTR) {
			reaped = true; /* ECHILD */
			break;
		}
		struct timespec ts = {.tv_sec = 0, .tv_nsec = 20 * 1000 * 1000};
		nanosleep(&ts, NULL);
	}
	if (!reaped) {
		kill(pid, SIGKILL);
		pid_t r;
		do {
			r = waitpid(pid, NULL, 0);
		} while (r < 0 && errno == EINTR);
	}
	b->daemon_pid = -1;
}

/* ---- part 3: the shim's connection, on the shim's loop -------------------- */

static void drop_connection(struct vitrin_a11y_bus *b) {
	if (b->bus_fd_src != NULL) {
		wl_event_source_remove(b->bus_fd_src);
		b->bus_fd_src = NULL;
	}
	if (b->bus_timer != NULL) {
		wl_event_source_remove(b->bus_timer);
		b->bus_timer = NULL;
	}
	if (b->bus != NULL) {
		b->bus = sd_bus_flush_close_unref(b->bus);
	}
}

void vitrin_a11y_bus_pump(struct vitrin_shim *s) {
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	if (b->bus == NULL) {
		return;
	}
	for (;;) {
		int r = sd_bus_process(b->bus, NULL);
		if (r < 0) {
			wlr_log(WLR_ERROR,
				"a11y-bus: the shim's bus connection failed (%s); the registry "
				"is gone and the app keeps running without one",
				strerror(-r));
			drop_connection(b);
			return;
		}
		if (r == 0) {
			break;
		}
	}
	/* Everything the socket held has been dispatched: the collector's
	 * coalescing point (a11y.h). */
	vitrin_a11y_round_end(s);

	int ev = sd_bus_get_events(b->bus);
	uint32_t mask = 0;
	if (ev > 0 && (ev & POLLIN)) {
		mask |= WL_EVENT_READABLE;
	}
	if (ev > 0 && (ev & POLLOUT)) {
		mask |= WL_EVENT_WRITABLE;
	}
	wl_event_source_fd_update(b->bus_fd_src, mask);

	uint64_t until = UINT64_MAX;
	int ms = 0; /* 0 disarms */
	if (sd_bus_get_timeout(b->bus, &until) >= 0 && until != UINT64_MAX) {
		struct timespec ts;
		clock_gettime(CLOCK_MONOTONIC, &ts);
		uint64_t now = (uint64_t)ts.tv_sec * 1000000u + (uint64_t)ts.tv_nsec / 1000u;
		ms = until <= now ? 1 : (int)((until - now + 999u) / 1000u);
		if (ms <= 0) {
			ms = 1;
		}
	}
	wl_event_source_timer_update(b->bus_timer, ms);
}

static int on_bus_fd(int fd, uint32_t mask, void *data) {
	(void)fd;
	(void)mask;
	vitrin_a11y_bus_pump(data);
	return 0;
}

static int on_bus_timer(void *data) {
	vitrin_a11y_bus_pump(data);
	return 0;
}

/* ---- part 4: the services --------------------------------------------------- */

static struct vitrin_shim *shim_of(void *userdata) {
	return userdata;
}

static int emit_desktop_children_changed(struct vitrin_a11y_bus *b, const char *how, int index,
		const char *bus_name, const char *path) {
	/* (detail, index, 0, child-as-variant, no properties): at-spi2-registryd's
	 * shape for the desktop's own children-changed. */
	return sd_bus_emit_signal(b->bus, ATSPI_ROOT_PATH, ATSPI_IFACE_EVENT_OBJECT,
		"ChildrenChanged", "siiva{sv}", how, index, 0, "(so)", bus_name, path, 0);
}

/* org.a11y.atspi.Socket.Embed((so) plug) -> (so) desktop.
 *
 * The plug is recorded under the SENDER's unique name, which the bus daemon
 * authenticated, not under the name the message body claims: a bridge sends
 * its own unique name anyway, and a body that names another connection is
 * logged and not believed. */
static int method_embed(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	struct vitrin_shim *s = shim_of(userdata);
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	const char *claimed = NULL, *path = NULL;
	int r = sd_bus_message_read(m, "(so)", &claimed, &path);
	if (r < 0) {
		return r;
	}
	const char *sender = sd_bus_message_get_sender(m);
	if (sender == NULL) {
		return sd_bus_error_set(error, SD_BUS_ERROR_ACCESS_DENIED, "no sender");
	}
	if (strcmp(claimed, sender) != 0) {
		wlr_log(WLR_INFO,
			"a11y-bus: Embed from %s names its root as %s's; recording it as %s's",
			sender, claimed, sender);
	}
	for (size_t i = 0; i < b->n_plugs; i++) {
		if (strcmp(b->plugs[i].bus_name, sender) == 0 && strcmp(b->plugs[i].path, path) == 0) {
			return sd_bus_reply_method_return(m, "(so)", b->unique_name, ATSPI_ROOT_PATH);
		}
	}
	if (b->n_plugs >= VITRIN_A11Y_MAX_PLUGS) {
		wlr_log(WLR_ERROR, "a11y-bus: refusing Embed of %s %s: %d roots already embedded",
			sender, path, VITRIN_A11Y_MAX_PLUGS);
		return sd_bus_error_setf(error, SD_BUS_ERROR_LIMITS_EXCEEDED,
			"at most %d accessible roots per realm", VITRIN_A11Y_MAX_PLUGS);
	}
	char *bn = strdup(sender);
	char *pp = strdup(path);
	if (bn == NULL || pp == NULL) {
		free(bn);
		free(pp);
		return -ENOMEM;
	}
	size_t idx = b->n_plugs++;
	b->plugs[idx].bus_name = bn;
	b->plugs[idx].path = pp;
	wlr_log(WLR_INFO, "a11y-bus: embedded %s %s (root %zu of %zu)", bn, pp, idx + 1, b->n_plugs);
	emit_desktop_children_changed(b, "add", (int)idx, bn, pp);
	/* The reply goes out before the walk's first read, so the app has its
	 * Embed answered before it is asked for its children. GTK 4 lists a
	 * window under its root only once that answer has come back, and says
	 * nothing when it starts to: asked first, it answered an empty list,
	 * which the mirror kept in 5 of 12 runs of an app whose Embed came after
	 * its window mapped (measured 2026-12-18, before a11y.c's climb, which
	 * may now recover it -- but only if the app signals again). */
	r = sd_bus_reply_method_return(m, "(so)", b->unique_name, ATSPI_ROOT_PATH);
	vitrin_a11y_root_embedded(s, bn, pp);
	return r;
}

static void remove_plug(struct vitrin_shim *s, size_t i) {
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	char *bn = b->plugs[i].bus_name;
	char *pp = b->plugs[i].path;
	memmove(&b->plugs[i], &b->plugs[i + 1], (b->n_plugs - i - 1) * sizeof(b->plugs[0]));
	b->n_plugs--;
	wlr_log(WLR_INFO, "a11y-bus: unembedded %s %s", bn, pp);
	if (b->bus != NULL) {
		emit_desktop_children_changed(b, "remove", (int)i, bn, pp);
	}
	free(bn);
	free(pp);
	vitrin_a11y_root_removed(s);
}

static int method_unembed(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)error;
	struct vitrin_shim *s = shim_of(userdata);
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	const char *claimed = NULL, *path = NULL;
	int r = sd_bus_message_read(m, "(so)", &claimed, &path);
	if (r < 0) {
		return r;
	}
	const char *sender = sd_bus_message_get_sender(m);
	for (size_t i = 0; sender != NULL && i < b->n_plugs; i++) {
		if (strcmp(b->plugs[i].bus_name, sender) == 0 && strcmp(b->plugs[i].path, path) == 0) {
			remove_plug(s, i);
			break;
		}
	}
	return sd_bus_reply_method_return(m, NULL);
}

/* A plug whose connection left is unembedded: the bus says so with
 * NameOwnerChanged(name, old, "") for the unique name. */
static int on_name_owner_changed(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)error;
	struct vitrin_shim *s = shim_of(userdata);
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	const char *name = NULL, *old_owner = NULL, *new_owner = NULL;
	if (sd_bus_message_read(m, "sss", &name, &old_owner, &new_owner) < 0) {
		return 0;
	}
	if (new_owner[0] != '\0') {
		return 0;
	}
	for (size_t i = b->n_plugs; i-- > 0;) {
		if (strcmp(b->plugs[i].bus_name, name) == 0) {
			remove_plug(s, i);
		}
	}
	return 0;
}

/* The desktop object: the root every embedded app hangs off, so a walker
 * that starts where an assistive technology starts -- the registry's root --
 * finds the app's tree. */
static int method_get_children(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)error;
	struct vitrin_a11y_bus *b = &shim_of(userdata)->a11y_bus;
	sd_bus_message *reply = NULL;
	int r = sd_bus_message_new_method_return(m, &reply);
	if (r < 0) {
		return r;
	}
	r = sd_bus_message_open_container(reply, 'a', "(so)");
	for (size_t i = 0; r >= 0 && i < b->n_plugs; i++) {
		r = sd_bus_message_append(reply, "(so)", b->plugs[i].bus_name, b->plugs[i].path);
	}
	if (r >= 0) {
		r = sd_bus_message_close_container(reply);
	}
	if (r >= 0) {
		r = sd_bus_send(NULL, reply, NULL);
	}
	sd_bus_message_unref(reply);
	return r;
}

static int method_get_child_at_index(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	struct vitrin_a11y_bus *b = &shim_of(userdata)->a11y_bus;
	int32_t index = -1;
	int r = sd_bus_message_read(m, "i", &index);
	if (r < 0) {
		return r;
	}
	if (index < 0 || (size_t)index >= b->n_plugs) {
		return sd_bus_error_setf(error, SD_BUS_ERROR_INVALID_ARGS, "no child at index %d", index);
	}
	return sd_bus_reply_method_return(m, "(so)", b->plugs[index].bus_name, b->plugs[index].path);
}

static int method_get_role(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)userdata;
	(void)error;
	return sd_bus_reply_method_return(m, "u", ATSPI_ROLE_DESKTOP_FRAME);
}

static int method_get_role_name(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)userdata;
	(void)error;
	return sd_bus_reply_method_return(m, "s", "desktop frame");
}

static int method_get_state(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)userdata;
	(void)error;
	return sd_bus_reply_method_return(m, "au", 2, 0u, 0u);
}

static int method_get_interfaces(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)userdata;
	(void)error;
	return sd_bus_reply_method_return(m, "as", 1, ATSPI_IFACE_ACCESSIBLE);
}

static int method_get_index_in_parent(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)userdata;
	(void)error;
	return sd_bus_reply_method_return(m, "i", -1);
}

static int method_get_attributes(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)userdata;
	(void)error;
	return sd_bus_reply_method_return(m, "a{ss}", 0);
}

static int prop_desktop_name(sd_bus *bus, const char *path, const char *interface,
		const char *property, sd_bus_message *reply, void *userdata, sd_bus_error *error) {
	(void)bus, (void)path, (void)interface, (void)property, (void)userdata, (void)error;
	return sd_bus_message_append(reply, "s", "main");
}

static int prop_empty_string(sd_bus *bus, const char *path, const char *interface,
		const char *property, sd_bus_message *reply, void *userdata, sd_bus_error *error) {
	(void)bus, (void)path, (void)interface, (void)property, (void)userdata, (void)error;
	return sd_bus_message_append(reply, "s", "");
}

static int prop_desktop_parent(sd_bus *bus, const char *path, const char *interface,
		const char *property, sd_bus_message *reply, void *userdata, sd_bus_error *error) {
	(void)bus, (void)path, (void)interface, (void)property, (void)userdata, (void)error;
	return sd_bus_message_append(reply, "(so)", "", ATSPI_NULL_PATH);
}

static int prop_desktop_child_count(sd_bus *bus, const char *path, const char *interface,
		const char *property, sd_bus_message *reply, void *userdata, sd_bus_error *error) {
	(void)bus, (void)path, (void)interface, (void)property, (void)error;
	struct vitrin_a11y_bus *b = &shim_of(userdata)->a11y_bus;
	return sd_bus_message_append(reply, "i", (int32_t)b->n_plugs);
}

/* org.a11y.atspi.Registry.GetRegisteredEvents() -> a(ss): (listener, event). */
static int method_get_registered_events(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)error;
	struct vitrin_a11y_bus *b = &shim_of(userdata)->a11y_bus;
	sd_bus_message *reply = NULL;
	int r = sd_bus_message_new_method_return(m, &reply);
	if (r < 0) {
		return r;
	}
	r = sd_bus_message_open_container(reply, 'a', "(ss)");
	for (size_t i = 0; r >= 0 && registered_events[i] != NULL; i++) {
		r = sd_bus_message_append(reply, "(ss)", b->unique_name, registered_events[i]);
	}
	if (r >= 0) {
		r = sd_bus_message_close_container(reply);
	}
	if (r >= 0) {
		r = sd_bus_send(NULL, reply, NULL);
	}
	sd_bus_message_unref(reply);
	return r;
}

/* org.a11y.Bus.GetAddress() -> s: on this bus, its own address. */
static int method_get_address(sd_bus_message *m, void *userdata, sd_bus_error *error) {
	(void)error;
	struct vitrin_a11y_bus *b = &shim_of(userdata)->a11y_bus;
	return sd_bus_reply_method_return(m, "s", b->address);
}

/* org.a11y.Status.{IsEnabled,ScreenReaderEnabled}: true, and constant. The
 * shim consumes the tree the way a screen reader does, so both are honest;
 * and a toolkit that sees neither never starts its bridge (Firefox reads
 * IsEnabled, Qt either one). Read-only: an app has no business switching
 * its own observer off. */
static int prop_true(sd_bus *bus, const char *path, const char *interface, const char *property,
		sd_bus_message *reply, void *userdata, sd_bus_error *error) {
	(void)bus, (void)path, (void)interface, (void)property, (void)userdata, (void)error;
	return sd_bus_message_append(reply, "b", 1);
}

static const sd_bus_vtable socket_vtable[] = {
	SD_BUS_VTABLE_START(0),
	SD_BUS_METHOD("Embed", "(so)", "(so)", method_embed, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("Unembed", "(so)", "", method_unembed, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_SIGNAL("Available", "(so)", 0),
	SD_BUS_VTABLE_END,
};

static const sd_bus_vtable desktop_vtable[] = {
	SD_BUS_VTABLE_START(0),
	SD_BUS_METHOD("GetChildren", "", "a(so)", method_get_children, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetChildAtIndex", "i", "(so)", method_get_child_at_index,
		SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetRole", "", "u", method_get_role, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetRoleName", "", "s", method_get_role_name, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetLocalizedRoleName", "", "s", method_get_role_name,
		SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetState", "", "au", method_get_state, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetInterfaces", "", "as", method_get_interfaces, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetIndexInParent", "", "i", method_get_index_in_parent,
		SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_METHOD("GetAttributes", "", "a{ss}", method_get_attributes,
		SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_PROPERTY("Name", "s", prop_desktop_name, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_PROPERTY("Description", "s", prop_empty_string, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_PROPERTY("Locale", "s", prop_empty_string, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_PROPERTY("AccessibleId", "s", prop_empty_string, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_PROPERTY("Parent", "(so)", prop_desktop_parent, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_PROPERTY("ChildCount", "i", prop_desktop_child_count, 0, 0),
	SD_BUS_VTABLE_END,
};

static const sd_bus_vtable event_object_vtable[] = {
	SD_BUS_VTABLE_START(0),
	SD_BUS_SIGNAL("ChildrenChanged", "siiva{sv}", 0),
	SD_BUS_VTABLE_END,
};

static const sd_bus_vtable registry_vtable[] = {
	SD_BUS_VTABLE_START(0),
	SD_BUS_METHOD("GetRegisteredEvents", "", "a(ss)", method_get_registered_events,
		SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_SIGNAL("EventListenerRegistered", "ssas", 0),
	SD_BUS_SIGNAL("EventListenerDeregistered", "ss", 0),
	SD_BUS_VTABLE_END,
};

static const sd_bus_vtable a11y_bus_vtable[] = {
	SD_BUS_VTABLE_START(0),
	SD_BUS_METHOD("GetAddress", "", "s", method_get_address, SD_BUS_VTABLE_UNPRIVILEGED),
	SD_BUS_VTABLE_END,
};

static const sd_bus_vtable a11y_status_vtable[] = {
	SD_BUS_VTABLE_START(0),
	SD_BUS_PROPERTY("IsEnabled", "b", prop_true, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_PROPERTY("ScreenReaderEnabled", "b", prop_true, 0, SD_BUS_VTABLE_PROPERTY_CONST),
	SD_BUS_VTABLE_END,
};

/* Connect, take both names, export everything, and put the connection on the
 * shim's event loop. */
static bool connect_and_serve(struct vitrin_shim *s) {
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	int r = sd_bus_new(&b->bus);
	if (r >= 0) {
		r = sd_bus_set_address(b->bus, b->address);
	}
	if (r >= 0) {
		r = sd_bus_set_bus_client(b->bus, 1);
	}
	if (r >= 0) {
		r = sd_bus_set_description(b->bus, "vitrin-shim-a11y");
	}
	if (r >= 0) {
		r = sd_bus_start(b->bus);
	}
	if (r < 0) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot connect to %s: %s", b->address, strerror(-r));
		return false;
	}
	const char *unique = NULL;
	r = sd_bus_get_unique_name(b->bus, &unique);
	if (r < 0 || unique == NULL || (b->unique_name = strdup(unique)) == NULL) {
		wlr_log(WLR_ERROR, "a11y-bus: no unique name on %s: %s", b->address,
			strerror(r < 0 ? -r : ENOMEM));
		return false;
	}

	/* Without ALLOW_REPLACEMENT, and before the app exists: the names are
	 * the shim's for the life of the bus (a11y_bus.h). */
	const char *names[] = { ATSPI_REGISTRY_NAME, A11Y_BUS_NAME };
	for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
		r = sd_bus_request_name(b->bus, names[i], 0);
		if (r < 0) {
			wlr_log(WLR_ERROR, "a11y-bus: cannot own %s: %s", names[i], strerror(-r));
			return false;
		}
	}

	struct {
		const char *path, *iface;
		const sd_bus_vtable *vt;
	} exports[] = {
		{ ATSPI_ROOT_PATH, ATSPI_IFACE_SOCKET, socket_vtable },
		{ ATSPI_ROOT_PATH, ATSPI_IFACE_ACCESSIBLE, desktop_vtable },
		{ ATSPI_ROOT_PATH, ATSPI_IFACE_EVENT_OBJECT, event_object_vtable },
		{ ATSPI_REGISTRY_PATH, ATSPI_IFACE_REGISTRY, registry_vtable },
		{ A11Y_BUS_PATH, A11Y_IFACE_BUS, a11y_bus_vtable },
		{ A11Y_BUS_PATH, A11Y_IFACE_STATUS, a11y_status_vtable },
	};
	for (size_t i = 0; i < sizeof(exports) / sizeof(exports[0]); i++) {
		r = sd_bus_add_object_vtable(b->bus, NULL, exports[i].path, exports[i].iface,
			exports[i].vt, s);
		if (r < 0) {
			wlr_log(WLR_ERROR, "a11y-bus: cannot export %s on %s: %s", exports[i].iface,
				exports[i].path, strerror(-r));
			return false;
		}
	}
	r = sd_bus_match_signal(b->bus, NULL, "org.freedesktop.DBus", "/org/freedesktop/DBus",
		"org.freedesktop.DBus", "NameOwnerChanged", on_name_owner_changed, s);
	if (r < 0) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot watch NameOwnerChanged: %s", strerror(-r));
		return false;
	}

	int fd = sd_bus_get_fd(b->bus);
	b->bus_fd_src = wl_event_loop_add_fd(s->loop, fd, WL_EVENT_READABLE, on_bus_fd, s);
	b->bus_timer = wl_event_loop_add_timer(s->loop, on_bus_timer, s);
	if (b->bus_fd_src == NULL || b->bus_timer == NULL) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot register the bus connection with the event loop");
		return false;
	}
	vitrin_a11y_bus_pump(s);
	return b->bus != NULL;
}

/* ---- bring-up and teardown -------------------------------------------------- */

bool vitrin_a11y_bus_init(struct vitrin_shim *s) {
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	if (b->active) {
		return true;
	}
	b->daemon_pid = -1;
	if (s->loop == NULL) {
		wlr_log(WLR_ERROR, "a11y-bus: no event loop to register with (bring-up order)");
		return false;
	}
	if (!vitrin_runtime_sibling(s, "a11y-bus", VITRIN_A11Y_BUS_SOCKET_NAME, b->path,
			sizeof(b->path), &b->in_realm)) {
		return false;
	}

	int listen_fd = bind_socket(b);
	if (listen_fd < 0) {
		return false;
	}
	int conf_fd = config_memfd();
	int ready[2] = { -1, -1 };
	if (conf_fd < 0 || pipe2(ready, O_CLOEXEC) != 0) {
		if (conf_fd >= 0) {
			wlr_log(WLR_ERROR, "a11y-bus: pipe2: %s", strerror(errno));
			close(conf_fd);
		}
		close(listen_fd);
		return false;
	}

	pid_t pid = spawn_daemon(listen_fd, conf_fd, ready[1]);
	/* The parent's copies go at once: the daemon holds its own, and a ready
	 * pipe whose write end the parent still held would never report EOF on
	 * the daemon's death. */
	int spawn_errno = errno;
	close(ready[1]);
	close(conf_fd);
	close(listen_fd);
	if (pid < 0) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot fork %s: %s", VITRIN_DBUS_DAEMON,
			strerror(spawn_errno));
		close(ready[0]);
		return false;
	}
	b->daemon_pid = pid;

	bool ready_ok = read_ready_line(ready[0], b->address, sizeof(b->address));
	close(ready[0]);
	if (!ready_ok) {
		reap_daemon(b);
		return false;
	}
	if (!connect_and_serve(s) || !vitrin_a11y_init(s)) {
		drop_connection(b);
		reap_daemon(b);
		free(b->unique_name);
		b->unique_name = NULL;
		return false;
	}
	b->active = true;
	/* Stated as fact, after bind_socket's fstatat and the daemon's ready line
	 * made it one. Acceptance scripts read this line. */
	wlr_log(WLR_INFO,
		"a11y-bus: serving %s (socket mode 0700, tier=%s) daemon_pid=%d registry=%s",
		b->path, b->in_realm ? "in-realm" : "host-path", (int)b->daemon_pid, b->unique_name);
	return true;
}

bool vitrin_a11y_bus_daemon_exited(struct vitrin_shim *s, pid_t pid, int status) {
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	if (b->daemon_pid <= 0 || pid != b->daemon_pid) {
		return false;
	}
	b->daemon_pid = -1;
	if (WIFEXITED(status)) {
		wlr_log(WLR_ERROR,
			"a11y-bus: %s (pid %d) exited status=%d; the app keeps running without "
			"an accessibility bus",
			VITRIN_DBUS_DAEMON, (int)pid, WEXITSTATUS(status));
	} else if (WIFSIGNALED(status)) {
		wlr_log(WLR_ERROR,
			"a11y-bus: %s (pid %d) killed by signal %d; the app keeps running "
			"without an accessibility bus",
			VITRIN_DBUS_DAEMON, (int)pid, WTERMSIG(status));
	}
	drop_connection(b);
	return true;
}

/* Every variable that can name a D-Bus bus to a client library, so the
 * composed environment can name exactly one. `DBUS_` as a whole prefix
 * rather than a list of today's spellings: SESSION/SYSTEM/STARTER addresses,
 * the starter's bus type, the legacy launch helpers' PID and WINDOWID -- and
 * whatever a future libdbus reads -- all go, because "the app reaches this bus
 * and only this bus" must not depend on this file knowing every name. */
static bool names_a_bus(const char *entry) {
	return strncmp(entry, "DBUS_", 5) == 0 || strncmp(entry, "AT_SPI_BUS_ADDRESS=", 19) == 0;
}

char **vitrin_a11y_bus_compose_env(const struct vitrin_shim *s) {
	const struct vitrin_a11y_bus *b = &s->a11y_bus;
	size_t n = 0;
	for (char **e = environ; e != NULL && *e != NULL; e++) {
		n++;
	}
	char **envp = calloc(n + 3, sizeof(*envp));
	if (envp == NULL) {
		wlr_log(WLR_ERROR, "a11y-bus: cannot allocate the app's environment");
		return NULL;
	}
	size_t k = 0;
	for (char **e = environ; e != NULL && *e != NULL; e++) {
		if (names_a_bus(*e)) {
			continue;
		}
		if ((envp[k] = strdup(*e)) == NULL) {
			goto oom;
		}
		k++;
	}
	/* With the bridge switched off (P2.5.5) the inherited addresses are
	 * still dropped above and none is added: the app gets no bus at all. */
	if (b->active) {
		if (asprintf(&envp[k], "AT_SPI_BUS_ADDRESS=%s", b->address) < 0) {
			envp[k] = NULL;
			goto oom;
		}
		k++;
		if (asprintf(&envp[k], "DBUS_SESSION_BUS_ADDRESS=%s", b->address) < 0) {
			envp[k] = NULL;
			goto oom;
		}
		k++;
	}
	envp[k] = NULL;
	return envp;

oom:
	wlr_log(WLR_ERROR, "a11y-bus: cannot allocate the app's environment");
	vitrin_a11y_bus_free_env(envp);
	return NULL;
}

void vitrin_a11y_bus_free_env(char **envp) {
	if (envp == NULL) {
		return;
	}
	for (char **e = envp; *e != NULL; e++) {
		free(*e);
	}
	free(envp);
}

void vitrin_a11y_bus_reap(struct vitrin_shim *s) {
	reap_daemon(&s->a11y_bus);
}

int vitrin_a11y_bus_fd(const struct vitrin_shim *s) {
	return s->a11y_bus.bus != NULL ? sd_bus_get_fd(s->a11y_bus.bus) : -1;
}

void vitrin_a11y_bus_finish(struct vitrin_shim *s) {
	struct vitrin_a11y_bus *b = &s->a11y_bus;
	drop_connection(b);
	/* After the connection, never before: closing it can still answer
	 * outstanding reads into the mirror. */
	vitrin_a11y_finish(s);
	/* Signalled here, WAITED FOR in vitrin_a11y_bus_reap -- after main.c has
	 * closed the core link. A fatal on the core link is log-and-CLOSE
	 * (conventions 5.2), and a teardown that held fd 3 open through the
	 * daemon's exit made the close the core observes late by however long a
	 * loaded machine took to schedule it: designation_receive.sh's
	 * fd_violation arm caught exactly that under a parallel `meson test`. */
	if (b->daemon_pid > 0) {
		kill(b->daemon_pid, SIGTERM);
	}
	while (b->n_plugs > 0) {
		remove_plug(s, b->n_plugs - 1);
	}
	free(b->unique_name);
	b->unique_name = NULL;
	b->active = false;
}
