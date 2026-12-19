/* main.c -- Vitrin OS Wayland shim entry point.
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * Owns the process lifecycle and the single load-bearing bring-up order:
 *
 *   upstream -> backend -> ledger -> designation socket -> accessibility bus
 *   -> globals -> output -> window -> bind socket -> start backend -> arm the
 *   core link -> run loop -> teardown
 *
 * The first step is first for a protocol reason, not a stylistic one. The
 * core's `configure` is "guaranteed to precede the processing of any shim
 * request: the shim performs one synchronous read at startup -- before it
 * begins serving its own private Wayland socket" (conventions 7.2), and it
 * carries the realm-view geometry every later phase is sized from. Reading
 * it before anything else exists is what lets the whole shim assume a
 * configured session instead of carrying a deferred-configure state machine.
 *
 * Every wlroots call lives behind one of the phase helpers (server.c /
 * globals.c / output.c / xdg.c) and every core-facing call behind
 * upstream.c, so this file stays a readable script of "what happens, in what
 * order".
 */
#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include <wayland-server-core.h>

#include <wlr/backend.h>
#include <wlr/util/log.h>

#include "ledger.h"
#include "server.h"
#include "upstream.h"

/* The generated wire header (P1.1.2 / #11) is the shim's only contract with
 * the protocol. The _Static_assert binds this binary to the wire framing at
 * compile time; wire.c is what puts bytes on the socket. */
#include "vitrin-protocol.h"
_Static_assert(VITRIN_HEADER_LEN == 8,
	"wire frame header must be 8 bytes (docs/protocol/00-conventions.md)");

/* Event-loop signal source: terminates the display so wl_display_run() returns
 * and vitrin_shim_finish() runs a clean teardown. Delivered via the loop's
 * signalfd, so it is not subject to async-signal-safety limits. The core
 * spawns and kills the shim by signal (P1.5.3 lifecycle); exit cleanly for it. */
static int handle_terminate(int sig, void *data) {
	(void)sig;
	wl_display_terminate((struct wl_display *)data);
	return 0;
}

/* Reap the app child and bring the realm down with it. Registered on the
 * event loop's SIGCHLD signalfd (like handle_terminate above), so it runs as
 * an ordinary callback, free of async-signal-safety limits -- it may waitpid,
 * log, and terminate the display. The core reaps the SHIM this same way
 * (P1.5.3); this is the shim reaping its APP. Terminating the display when the
 * app exits is what makes the realm come down with its one app (no zombies,
 * one shim/one app/one universe). */
static int handle_sigchld(int sig, void *data) {
	(void)sig;
	struct vitrin_shim *s = data;
	int status;
	pid_t pid;
	while ((pid = waitpid(-1, &status, WNOHANG)) > 0) {
		/* The shim's other child: the accessibility bus daemon (P2.1.3).
		 * Its death is recorded and survived -- the app keeps running
		 * without a bus -- never mistaken for the app's. */
		if (vitrin_a11y_bus_daemon_exited(s, pid, status)) {
			continue;
		}
		if (pid != s->app_pid) {
			continue; /* not the app we track */
		}
		s->app_pid = -1;
		if (WIFEXITED(status)) {
			wlr_log(WLR_INFO, "app (pid %d) exited status=%d; terminating realm",
				(int)pid, WEXITSTATUS(status));
		} else if (WIFSIGNALED(status)) {
			wlr_log(WLR_INFO, "app (pid %d) killed by signal %d; terminating realm",
				(int)pid, WTERMSIG(status));
		}
		wl_display_terminate(s->display);
	}
	return 0;
}

/* Fork and exec the app the core conveyed after `--`, if any. The app inherits
 * the core-composed WAYLAND_DISPLAY + XDG_RUNTIME_DIR set just above and talks
 * to THIS shim, not the host compositor. It must inherit none of the shim's
 * private descriptors -- fd 3 (the core link) above all, since a live channel
 * to the TCB in a confined app is the whole confinement gone. All the shim's
 * fds are close-on-exec: fd 3 (wire.c re-arms FD_CLOEXEC), the Wayland listen
 * socket and the event-loop epoll fd (libwayland opens both with SOCK/EPOLL
 * _CLOEXEC), the renderer/DRM fds (wlroots opens them O_CLOEXEC), and the
 * designation relay's two (P2.6.7): the `designation.sock` listener
 * (SOCK_CLOEXEC at creation) and the event loop's own dup of it
 * (`wl_os_dupfd_cloexec`). Two, not four, at this point: no connection can
 * have been accepted yet, because the event loop has not run before the fork
 * -- and when one is, `accept4` gives it SOCK_CLOEXEC and the loop dups it
 * close-on-exec the same way. An app that inherited the LISTENER could accept
 * its own realm's connectors, which is a confusion rather than an escalation
 * (one realm, one trust domain), but still not its to have. So execve drops
 * every one.
 * We assert three flags before forking rather than trust them: fd 3's, the
 * one descriptor whose leak matters most; the designation listener's; and
 * the accessibility bus connection's (P2.1.3), the one this file's bring-up
 * order most recently added -- sd-bus opens it SOCK_CLOEXEC, and an app that
 * inherited it could speak AS the realm's registry. The bus daemon's
 * listener needs no check: the shim closed its own copy the moment the
 * daemon was forked (a11y_bus.c), so there is nothing left to leak.
 *
 * The app is exec'd with an environment COMPOSED here rather than inherited
 * whole: the shim's own, less every variable naming a D-Bus bus, plus
 * `AT_SPI_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS` both naming the
 * realm's private accessibility bus (a11y_bus.h). The core injects no bus
 * address (crates/vitrin-core/src/spawn.rs) and still does not; the shim,
 * which owns the bus, is the only party that names it. Returns false only
 * on a fork or allocation failure the caller must treat as a bring-up
 * failure; on execve failure the CHILD _exit(127)s and the parent learns via
 * SIGCHLD. */
static bool vitrin_spawn_app(struct vitrin_shim *s) {
	if (s->cfg.app_argv == NULL) {
		wlr_log(WLR_INFO, "no app command after `--`; spawning nothing");
		/* Nobody will enter the app domain, so nobody needs its ruleset. */
		vitrin_app_landlock_release(s);
		return true;
	}
	if (!s->cfg.standalone) {
		int fl = fcntl(VITRIN_CORE_FD, F_GETFD);
		if (fl < 0 || (fl & FD_CLOEXEC) == 0) {
			wlr_log(WLR_ERROR,
				"fd %d is not FD_CLOEXEC before app spawn; refusing to leak the "
				"core connection to the confined app",
				VITRIN_CORE_FD);
			return false;
		}
	}
	/* UNCONDITIONALLY -- outside the standalone guard above, because the
	 * relay serves in --no-upstream mode too (there is no core to receive
	 * designations from, but the socket, its mode and its refusal to share a
	 * name are what the acceptance arms for it measure, and a standalone
	 * shim that spawned an app with the listener open would be a different
	 * binary from the one the core runs). A listener at -1 here means the
	 * bring-up order in main() was changed under this assertion. */
	{
		int lfd = s->designation.listen_fd;
		int fl = lfd >= 0 ? fcntl(lfd, F_GETFD) : -1;
		if (fl < 0 || (fl & FD_CLOEXEC) == 0) {
			wlr_log(WLR_ERROR,
				"the designation listener (fd %d) is not FD_CLOEXEC before app "
				"spawn; refusing to leak the realm's designation socket to the "
				"confined app",
				lfd);
			return false;
		}
	}
	/* The app domain's ruleset (P2.6.11) is the third descriptor the parent
	 * holds at this point and the child must not keep past execv. The kernel
	 * opens it O_CLOEXEC; asserted rather than trusted, on the two checks
	 * above's precedent. An app holding it could not widen anything -- nested
	 * domains only intersect -- but it is the shim's descriptor, not the
	 * app's, and the rule here is that the app inherits none of those. */
	if (s->app_domain.ruleset_fd >= 0) {
		int fl = fcntl(s->app_domain.ruleset_fd, F_GETFD);
		if (fl < 0 || (fl & FD_CLOEXEC) == 0) {
			wlr_log(WLR_ERROR,
				"the app domain's ruleset (fd %d) is not FD_CLOEXEC before app spawn; "
				"refusing to hand it to the confined app",
				s->app_domain.ruleset_fd);
			return false;
		}
	}
	if (s->a11y_bus.bus != NULL) {
		int bfd = vitrin_a11y_bus_fd(s);
		int fl = bfd >= 0 ? fcntl(bfd, F_GETFD) : -1;
		if (fl < 0 || (fl & FD_CLOEXEC) == 0) {
			wlr_log(WLR_ERROR,
				"the accessibility bus connection (fd %d) is not FD_CLOEXEC before "
				"app spawn; refusing to hand the confined app the registry's "
				"connection",
				bfd);
			return false;
		}
	}
	/* Composed BEFORE the fork, so the child does nothing but execve it. */
	char **envp = vitrin_a11y_bus_compose_env(s);
	if (envp == NULL) {
		return false;
	}
	pid_t pid = fork();
	if (pid < 0) {
		wlr_log(WLR_ERROR, "cannot fork the app: %s", strerror(errno));
		vitrin_a11y_bus_free_env(envp);
		return false;
	}
	if (pid == 0) {
		/* Child: async-signal-safe only, from here to execv.
		 *
		 * Restore the default signal mask first. The shim runs its own
		 * SIGTERM/SIGINT/SIGCHLD through the event loop's signalfd, which
		 * blocks them process-wide -- and fork inherits that blocked mask
		 * across execve. An app left with SIGTERM blocked cannot be killed by
		 * it, and SIGTERM is exactly how both the core's teardown ladder
		 * (P1.5.3) and this shim's own vitrin_reap_app bring the app down; a
		 * blocked-mask app would wedge teardown. sigprocmask is
		 * async-signal-safe and the post-fork child is single-threaded. */
		sigset_t empty;
		sigemptyset(&empty);
		sigprocmask(SIG_SETMASK, &empty, NULL);
		/* The second Landlock domain (P2.6.11, app_landlock.h), entered here
		 * and nowhere else: after the fork, so the shim itself never holds
		 * it and can still unlink and rebind its own sockets; before execv,
		 * so the app and every descendant inherit it. A failure is a refused
		 * app, never an app that runs without the domain: 126 is the shell's
		 * "found but cannot execute", and the message is a constant so the
		 * write stays async-signal-safe. */
		if (vitrin_app_landlock_enter(s->app_domain.ruleset_fd) != 0) {
			static const char msg[] =
				"vitrin-shim: cannot enter the app's Landlock domain; not executing the app\n";
			ssize_t w = write(STDERR_FILENO, msg, sizeof(msg) - 1);
			(void)w;
			_exit(126);
		}
		/* The absolute program the core already audited -- execv, never
		 * execvp, so no $PATH search can substitute a different binary than
		 * the audited one. On failure the child dies with 127, the shell's
		 * "cannot exec" code, and the parent sees it via SIGCHLD. */
		execve(s->cfg.app_argv[0], s->cfg.app_argv, envp);
		_exit(127);
	}
	vitrin_a11y_bus_free_env(envp);
	s->app_pid = pid;
	vitrin_app_landlock_release(s);
	wlr_log(WLR_INFO, "spawned app pid=%d: %s", (int)pid, s->cfg.app_argv[0]);
	return true;
}

/* Take the app down with the shim: SIGTERM it and reap it, so a shim told to
 * exit (the SIGTERM/SIGINT teardown and the err: path) never orphans its app
 * (P1.5.2: "killing the shim removes the surface and the app; the core
 * survives"). Idempotent -- a no-op once SIGCHLD has already reaped the app
 * (app_pid == -1) or when none was ever spawned. */
static void vitrin_reap_app(struct vitrin_shim *s) {
	if (s->app_pid <= 0) {
		return;
	}
	pid_t pid = s->app_pid;
	/* SIGTERM first, then a brief grace before escalating to SIGKILL --
	 * mirroring the core's own shim-shutdown ladder (P1.5.3): a well-behaved
	 * app exits on the term, and one that will not must still never wedge the
	 * shim's teardown. ~2s in 20ms polls. */
	kill(pid, SIGTERM);
	bool reaped = false;
	for (int i = 0; i < 100; i++) {
		pid_t r = waitpid(pid, NULL, WNOHANG);
		if (r == pid) {
			reaped = true;
			break;
		}
		if (r < 0 && errno != EINTR) {
			break; /* ECHILD: already reaped by the SIGCHLD handler */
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
		wlr_log(WLR_INFO, "app (pid %d) did not exit on SIGTERM; killed and reaped", (int)pid);
	} else {
		wlr_log(WLR_INFO, "app (pid %d) reaped on shim teardown", (int)pid);
	}
	s->app_pid = -1;
}

static void parse_args(int argc, char **argv, struct vitrin_config *cfg) {
	cfg->socket_name = NULL;
	cfg->dmabuf = false;
	cfg->standalone = false;
	cfg->width = 1280;
	cfg->height = 720;
	cfg->globals_log = NULL;
	cfg->a11y_mirror = NULL;
	cfg->a11y_off = false;
	cfg->probe_globals = false;
	cfg->probe_filter = NULL;
	cfg->app_argv = NULL;
	cfg->app_argc = 0;
	memset(&cfg->app_landlock, 0, sizeof(cfg->app_landlock));

	for (int i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--dmabuf") == 0) {
			cfg->dmabuf = true;
		} else if (strcmp(argv[i], "--no-upstream") == 0) {
			cfg->standalone = true;
		} else if (strcmp(argv[i], "--probe-globals") == 0) {
			cfg->probe_globals = true;
		} else if (strncmp(argv[i], "--probe-globals=", 16) == 0) {
			cfg->probe_globals = true;
			cfg->probe_filter = argv[i] + 16;
		} else if (strncmp(argv[i], "--app-landlock=", 15) == 0) {
			/* The app's second Landlock domain (P2.6.11). Only the core
			 * passes it, for a confined realm, as the session's own
			 * `--landlock` request; `off` is never spelled here -- an absent
			 * flag is how the core says it. */
			if (cfg->app_landlock.requested ||
					!vitrin_app_landlock_parse_mode(&cfg->app_landlock, argv[i] + 15)) {
				fprintf(stderr,
					"--app-landlock takes `highest` or `abi:N` (N in 1..%d), once\n",
					VITRIN_APP_LANDLOCK_BUILD_MAX_RUNG);
				exit(2);
			}
		} else if (strncmp(argv[i], "--app-landlock-keep=", 20) == 0) {
			if (!vitrin_app_landlock_add_keep(&cfg->app_landlock, argv[i] + 20)) {
				fprintf(stderr,
					"--app-landlock-keep takes an absolute path, at most %d times\n",
					VITRIN_APP_LANDLOCK_MAX_KEEPS);
				exit(2);
			}
		} else if (strcmp(argv[i], "--socket") == 0 && i + 1 < argc) {
			cfg->socket_name = argv[++i];
		} else if (strcmp(argv[i], "--globals-log") == 0 && i + 1 < argc) {
			cfg->globals_log = argv[++i];
		} else if (strcmp(argv[i], "--a11y-mirror") == 0 && i + 1 < argc) {
			cfg->a11y_mirror = argv[++i];
		} else if (strcmp(argv[i], "--no-a11y") == 0) {
			cfg->a11y_off = true;
		} else if (strcmp(argv[i], "--width") == 0 && i + 1 < argc) {
			cfg->width = atoi(argv[++i]);
		} else if (strcmp(argv[i], "--height") == 0 && i + 1 < argc) {
			cfg->height = atoi(argv[++i]);
		} else if (strcmp(argv[i], "--") == 0) {
			/* Everything after `--` is the app command the core wants
			 * this shim to exec (the core→shim argv contract of
			 * P1.5.4 / #103: `<shim> [shim-args] -- <app> <app-args>`).
			 * Capture it as the app command to fork/exec once the session
			 * is up (#104). `argv[argc]` is a guaranteed NULL, so
			 * `&argv[i + 1]` is already the NULL-terminated vector execv
			 * wants -- no copy. An EMPTY tail (`--` with nothing after it,
			 * or no `--` at all) leaves app_argv NULL: the shim spawns
			 * nothing, which preserves --no-upstream dev mode and the
			 * acceptance tests that run the shim with no app. */
			if (i + 1 < argc) {
				cfg->app_argv = &argv[i + 1];
				cfg->app_argc = argc - (i + 1);
			}
			break;
		} else {
			fprintf(stderr,
				"usage: %s [--socket NAME] [--dmabuf] [--no-upstream] "
				"[--width W] [--height H] [--globals-log PATH] [--a11y-mirror PATH] [--no-a11y] "
				"[--probe-globals[=IFACE,IFACE,...]] "
				"[--app-landlock=MODE --app-landlock-keep=PATH...]\n",
				argv[0]);
			exit(2);
		}
	}

	/* --socket wins; else honor an inherited $WAYLAND_DISPLAY (the spawn
	 * contract of P1.5.2 names the private socket this way); else default. */
	if (cfg->socket_name == NULL) {
		cfg->socket_name = getenv("WAYLAND_DISPLAY");
	}
	if (cfg->socket_name == NULL || cfg->socket_name[0] == '\0') {
		cfg->socket_name = "vitrin-shim-0";
	}

	/* Environment fallbacks for the two DIAGNOSTIC knobs, so a bring-up run
	 * under the REAL core can request the globals ledger and probe catalogue.
	 *
	 * The production spawn path (P1.5.4 / #103) has the core convey ONLY the
	 * app command after `--`; it controls the shim's ENVIRONMENT, not its
	 * leading argv (crates/vitrin-core/src/spawn.rs). A realm's environment
	 * grows by exactly one route -- the realm's `env_allow` list, which
	 * copies named values from the core's own environment into the shim's --
	 * so these names are how the real-core Firefox render gate
	 * (tests/integration/test_real_firefox.py) asks this shim for the same
	 * globals-touched evidence firefox_bringup.sh gathers under the mock core.
	 * Both mirror the $WAYLAND_DISPLAY fallback just above: an explicit flag
	 * always wins, the env only fills a field the argv left unset. Neither
	 * changes what the shim advertises to a normal app (both default off), so
	 * the isolation-invisible wire contract (PRD Doc 2 §4.5) is untouched. */
	if (cfg->globals_log == NULL) {
		const char *env = getenv("VITRIN_SHIM_GLOBALS_LOG");
		if (env != NULL && env[0] != '\0') {
			cfg->globals_log = env;
		}
	}
	/* The accessibility mirror's dump (a11y.h) follows the same rule, for
	 * the same reason: a real-core gate asks for it by environment. */
	if (cfg->a11y_mirror == NULL) {
		const char *env = getenv("VITRIN_SHIM_A11Y_MIRROR");
		if (env != NULL && env[0] != '\0') {
			cfg->a11y_mirror = env;
		}
	}
	/* The bridge switch (P2.5.5) likewise. Only the exact word `off` turns
	 * it off; the ledger's `a11y-bridge:` record says which run this was,
	 * so a misspelt value is visible rather than silently believed. */
	if (!cfg->a11y_off) {
		const char *env = getenv("VITRIN_SHIM_A11Y");
		if (env != NULL && strcmp(env, "off") == 0) {
			cfg->a11y_off = true;
		}
	}
	if (!cfg->probe_globals) {
		const char *env = getenv("VITRIN_SHIM_PROBE_GLOBALS");
		if (env != NULL && env[0] != '\0') {
			/* Any non-empty value arms the whole catalogue -- the bare
			 * `--probe-globals` form. A filtered probe stays argv-only:
			 * bisecting the catalogue is an interactive developer act, not
			 * something a spawned realm needs to express. */
			cfg->probe_globals = true;
		}
	}
	if (cfg->width <= 0 || cfg->height <= 0) {
		fprintf(stderr, "width/height must be positive\n");
		exit(2);
	}
	/* The two halves of the app domain travel together or not at all. A keep
	 * with no domain is an argv the core assembled wrong; a domain with no
	 * keeps would withhold the three rights from the whole realm, which is an
	 * argv assembled wrong in the other direction. Both are refused rather
	 * than guessed at. */
	if (cfg->app_landlock.requested != (cfg->app_landlock.keep_count > 0)) {
		fprintf(stderr,
			"--app-landlock and --app-landlock-keep are given together or not at all\n");
		exit(2);
	}
}

int main(int argc, char **argv) {
	wlr_log_init(WLR_DEBUG, NULL);

	struct vitrin_shim s = {0};
	/* No app forked yet: -1, not the 0 that `= {0}` leaves (0 is a legal pid,
	 * so a bare zero would make vitrin_reap_app try to signal process 0's whole
	 * group on an early teardown). */
	s.app_pid = -1;
	s.app_domain.ruleset_fd = -1;
	/* Before the standalone/upstream branch below, because teardown runs on
	 * both: this is what makes every descriptor the shim owns start at -1
	 * rather than at 0 (see vitrin_upstream_init). */
	vitrin_upstream_init(&s);
	parse_args(argc, argv, &s.cfg);

	/* Phase A0. Refusing to start without fd 3 is the point: holding that
	 * descriptor IS being a realm's shim (there is no handshake and no
	 * credential), so a process that starts without one is not a shim and
	 * should not pretend to be. --no-upstream is the explicit opt-out for
	 * development and for the globals acceptance test. */
	if (!s.cfg.standalone) {
		if (!vitrin_upstream_open(&s)) {
			wlr_log(WLR_ERROR, "no usable core connection; refusing to start");
			goto err;
		}
	} else {
		wlr_log(WLR_INFO,
			"--no-upstream: running with no core connection. Nothing is "
			"forwarded and the app is paced locally.");
	}

	if (!vitrin_backend_bringup(&s)) {
		wlr_log(WLR_ERROR, "backend bring-up failed");
		goto err;
	}
	/* Before the globals, not after: the ledger learns what was advertised
	 * from the `wl_registry.global` events on the wire, and the client's
	 * first roundtrip -- which is all of the interesting traffic -- happens
	 * the instant the socket below is bound. Instrumenting late would leave
	 * exactly the discovery phase unobserved. */
	vitrin_ledger_init(&s);
	/* Right after the ledger (its first record needs one) and BEFORE the
	 * Wayland socket is bound and the core link armed: frames the core
	 * batched behind `configure` are dispatched inside `vitrin_upstream_start`
	 * -> `vitrin_wire_arm`, before the loop runs, and a `designation` among
	 * them must meet an initialised relay (as `no_client`, since no app can
	 * have connected yet), never an uninitialised one. Fatal on failure, the
	 * same posture as the Wayland bind below. */
	if (!vitrin_designation_init(&s)) {
		wlr_log(WLR_ERROR, "designation socket bring-up failed");
		goto err;
	}
	/* The accessibility bus (P2.1.3): beside the designation socket, by the
	 * same directory rule, and long before the app is forked -- its names
	 * must be the shim's before the app can ask for them, and the app's
	 * environment is composed from its address. Fatal on failure, the same
	 * posture as the two sockets either side of it. */
	if (s.cfg.a11y_off) {
		/* Switched off (P2.5.5): nothing is spawned or registered, and
		 * every teardown step below is a no-op on the zeroed state. */
		s.a11y_bus.daemon_pid = -1;
		vitrin_ledger_a11y_bridge(&s, false);
	} else if (!vitrin_a11y_bus_init(&s)) {
		wlr_log(WLR_ERROR, "accessibility bus bring-up failed");
		goto err;
	} else {
		vitrin_ledger_a11y_bridge(&s, true);
	}
	if (!vitrin_create_globals(&s)) {
		wlr_log(WLR_ERROR, "global creation failed");
		goto err;
	}
	if (!vitrin_setup_output(&s)) {
		wlr_log(WLR_ERROR, "output setup failed");
		goto err;
	}
	if (!vitrin_setup_xdg(&s)) {
		wlr_log(WLR_ERROR, "xdg-shell setup failed");
		goto err;
	}

	/* Only now, with the session configured and the compositor built, is the
	 * app allowed to exist. */
	/* wl_display_add_socket returns 0 on success, -1 on failure. */
	if (wl_display_add_socket(s.display, s.cfg.socket_name) != 0) {
		wlr_log(WLR_ERROR, "failed to bind Wayland socket '%s'", s.cfg.socket_name);
		goto err;
	}
	/* Name our own socket so a child app spawned from this process talks to
	 * us, not to the host compositor. */
	setenv("WAYLAND_DISPLAY", s.cfg.socket_name, 1);

	if (!wlr_backend_start(s.backend)) {
		wlr_log(WLR_ERROR, "backend start failed");
		goto err;
	}

	/* Phase A1: from here the core link is pumped by the same event loop
	 * that serves the app, so a `frame_done` from the core and a commit from
	 * the app are dispatched by one thread in arrival order. */
	if (!vitrin_upstream_start(&s)) {
		wlr_log(WLR_ERROR, "cannot serve the core connection");
		goto err;
	}

	/* Shut down cleanly on the signals the core (or a user) will send. */
	wl_event_loop_add_signal(s.loop, SIGTERM, handle_terminate, s.display);
	wl_event_loop_add_signal(s.loop, SIGINT, handle_terminate, s.display);
	/* Reap the app and bring the realm down when it exits. Armed BEFORE the
	 * fork below, so the child's exit can never race ahead of a handler that
	 * is not yet on the loop. */
	wl_event_loop_add_signal(s.loop, SIGCHLD, handle_sigchld, &s);

	/* The app's second Landlock domain (P2.6.11), built now because only now
	 * is every socket the shim owns in its runtime directory bound -- the
	 * Wayland socket above, `designation.sock` in phase B -- and built in the
	 * parent because building it opens paths, allocates and logs, none of
	 * which the post-fork child may do. Fails closed: no domain, no app. */
	if (!vitrin_app_landlock_prepare(&s)) {
		wlr_log(WLR_ERROR, "the app's Landlock domain could not be built; not spawning the app");
		goto err;
	}

	/* Only now -- session configured, compositor built, socket bound, backend
	 * and core link running, reaper armed, app domain built -- is the app
	 * forked and exec'd. */
	if (!vitrin_spawn_app(&s)) {
		wlr_log(WLR_ERROR, "app spawn failed");
		goto err;
	}

	wlr_log(WLR_INFO,
		"vitrin-shim up: WAYLAND_DISPLAY=%s view=%dx%d dmabuf=%d upstream=%d "
		"wire_protocol_v%u",
		s.cfg.socket_name, s.cfg.width, s.cfg.height, (int)s.cfg.dmabuf,
		(int)s.up.active, VITRIN_PROTOCOL_VERSION);

	wl_display_run(s.display); /* blocks until wl_display_terminate() */

	wlr_log(WLR_INFO,
		"vitrin-shim down: forwarded=%llu deferred=%llu lost=%llu "
		"damage_rects=%llu frame_dones=%llu buffer_dones=%llu",
		(unsigned long long)s.up.frames_forwarded,
		(unsigned long long)s.up.frames_deferred,
		(unsigned long long)s.up.frames_lost,
		(unsigned long long)s.up.damage_rects_sent,
		(unsigned long long)s.up.frame_dones,
		(unsigned long long)s.up.buffer_dones);

	/* Take the app down with the shim before releasing the compositor it
	 * renders into, so a shim exit never orphans its app; then the bus the
	 * app was speaking on, so its last messages had somewhere to go. */
	vitrin_reap_app(&s);
	vitrin_a11y_bus_finish(&s);
	vitrin_shim_finish(&s);
	/* Last: the bus daemon was signalled above, and is waited for only now
	 * that the core link is closed (a11y_bus.h says why the order matters). */
	vitrin_a11y_bus_reap(&s);
	return 0;

err:
	vitrin_app_landlock_release(&s);
	vitrin_reap_app(&s);
	vitrin_a11y_bus_finish(&s);
	vitrin_shim_finish(&s);
	vitrin_a11y_bus_reap(&s);
	return 1;
}
