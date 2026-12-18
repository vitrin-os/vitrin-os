/* a11y_bus.h -- the shim's private accessibility bus (P2.1.3, issue #325).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * WHAT THIS IS. Every shim runs its own `dbus-daemon`, listening on one socket
 * in the realm's runtime directory -- `a11y-bus`, beside the Wayland socket,
 * which is `/run/vitrin/a11y-bus` (`IN_REALM_A11Y_BUS`,
 * crates/vitrin-realm-init/src/lib.rs) at the shipped isolation tier -- and
 * execs its app with `AT_SPI_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS` both
 * naming that bus and nothing else. On it, the shim itself owns the two names
 * a toolkit looks for before it will publish a single accessible:
 *
 *   - `org.a11y.atspi.Registry`, the accessibility REGISTRY: `Socket.Embed`
 *     (where an app's bridge registers its root), the desktop object the
 *     embedded roots hang off, and the registered-event list a bridge reads
 *     to decide which signals anyone wants;
 *   - `org.a11y.Bus`, the name a toolkit asks on its SESSION bus for the
 *     accessibility bus's address and for whether accessibility is on
 *     (`org.a11y.Status.IsEnabled`). Here the session bus IS the a11y bus, so
 *     the answer is the same address.
 *
 * WHY AN OWN BUS, AND NOT THE HOST SESSION'S. A process that can reach the
 * host session's accessibility bus can read and drive every accessible app
 * on the desktop -- that is what AT-SPI is for -- which is the backdoor PRD
 * §1.3 names. Pointing the app at a bus that holds nothing but its own shim
 * closes it by construction rather than by policy: the composed environment
 * names no other bus, and at `--isolation=default` the realm's mount table
 * has no other bus to name (crates/vitrin-core/src/spawn.rs, "The session
 * D-Bus hole"). The core injects no `DBUS_SESSION_BUS_ADDRESS` and still does
 * not: the address is composed HERE, by the process that owns the bus.
 * P2.1.10 is the adversarial test that the backdoor is closed.
 *
 * THE BIND IS THE SHIM'S, NOT THE DAEMON'S. The shim creates, binds, verifies
 * and listens on the socket itself -- the same four resolutions as
 * `designation.sock` (designation.c): probe the old node, refuse anything
 * that is not a stale socket, bind at exactly 0700, verify with a
 * non-following stat -- and hands the LISTENING descriptor to `dbus-daemon`
 * by socket activation (`<listen>systemd:</listen>`, `LISTEN_FDS=1`). So the
 * node's mode is a fact this file established and checked, never a property
 * of a daemon's umask handling, and the daemon never resolves the path at all.
 *
 * NO ACTIVATION, NO HOST CONFIGURATION. The daemon reads a configuration this
 * file writes into a sealed memfd, never `session.conf`: no `<servicedir>`,
 * so nothing on the host can be activated onto the bus, and no `<include>`,
 * so nothing on the host can widen it.
 *
 * NAMES BEFORE THE APP. Both names are requested, without
 * `ALLOW_REPLACEMENT`, during bring-up and before the app is forked. The bus
 * policy cannot tell the shim from its app -- they are one uid in a
 * single-id map, the same reason mode bits cannot separate them on the socket
 * (`IN_REALM_A11Y_BUS`'s published residual) -- so the ordering is the
 * guarantee: an app that asks for `org.a11y.atspi.Registry` finds it taken
 * and cannot replace it.
 */
#ifndef VITRIN_A11Y_BUS_H
#define VITRIN_A11Y_BUS_H

#include <stdbool.h>
#include <stddef.h>
#include <sys/types.h>

#include <wayland-server-core.h>

struct vitrin_shim;
struct sd_bus;
struct sd_bus_slot;

/* The socket's name inside the runtime directory. The in-realm absolute path
 * is `IN_REALM_A11Y_BUS`; the test in crates/vitrin-realm-init/src/lib.rs
 * holds the two spellings together. */
#define VITRIN_A11Y_BUS_SOCKET_NAME "a11y-bus"

/* `sizeof(((struct sockaddr_un *)0)->sun_path)`: 108 on Linux. */
#define VITRIN_A11Y_BUS_PATH_MAX 108

/* `unix:path=<108>,guid=<32 hex>` plus slack. */
#define VITRIN_A11Y_BUS_ADDRESS_MAX 256

/* How long bring-up waits for the daemon to print its address -- the moment
 * it is serving. A daemon reading a memfd and adopting a ready listener is up
 * in milliseconds; the budget is for a loaded CI runner, and running out of
 * it is a bring-up failure with the reason logged, never a shim that serves
 * an app a bus nobody answers on. */
#define VITRIN_A11Y_BUS_READY_MS 5000

/* At most this many apps may embed a root in the registry. One realm runs one
 * app, but an app may open more than one bridge (a toolkit plus a plugin
 * runtime), and a fixed table keeps the registry free of app-driven
 * allocation. An Embed past the cap is refused with an error the bridge
 * logs; it is never silently dropped. */
#define VITRIN_A11Y_MAX_PLUGS 8

/* One embedded accessible root: the app connection's unique name and the
 * object path its bridge registered. */
struct vitrin_a11y_plug {
	char *bus_name;
	char *path;
};

struct vitrin_a11y_bus {
	bool active;
	/* The socket node, and whether its directory is exactly the in-realm
	 * runtime directory (`tier=in-realm` in the log line, as for
	 * designation.sock). */
	char path[VITRIN_A11Y_BUS_PATH_MAX];
	bool in_realm;
	/* What the app's environment carries, verbatim: the address the daemon
	 * printed once it was serving, guid included, so a client that connects
	 * verifies it reached THIS daemon instance. */
	char address[VITRIN_A11Y_BUS_ADDRESS_MAX];
	/* The daemon child, or -1. main.c's SIGCHLD handler routes its exit
	 * here (`vitrin_a11y_bus_daemon_exited`). */
	pid_t daemon_pid;
	/* The shim's own client connection: registry, org.a11y.Bus, and (P2.1.4)
	 * the collector all speak through it. */
	struct sd_bus *bus;
	struct wl_event_source *bus_fd_src;
	struct wl_event_source *bus_timer;
	/* The shim's own unique name on the bus: the desktop object's owner, and
	 * the listener named in the registered-event list. */
	char *unique_name;
	/* The registry's embedded roots, in embed order. */
	struct vitrin_a11y_plug plugs[VITRIN_A11Y_MAX_PLUGS];
	size_t n_plugs;
};

/* Bring the bus up: bind the socket, start the daemon, connect, take both
 * names, export the registry. Must run after the event loop exists and
 * BEFORE the app is forked (the names must be the shim's before the app can
 * ask for them, and the app's environment is composed from `address`).
 * False, with the reason logged, on any failure -- fatal to bring-up, the
 * same posture as the Wayland and designation sockets: a realm whose app
 * cannot reach its accessibility bus is not the realm the core asked for. */
bool vitrin_a11y_bus_init(struct vitrin_shim *s);

/* Compose the app's environment: the shim's own `environ`, less every
 * variable that can name a D-Bus bus or turn the accessibility bridge off,
 * plus `AT_SPI_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS` set to `address`.
 * Returns a NULL-terminated vector the caller frees with
 * `vitrin_a11y_bus_free_env`, or NULL (logged) on allocation failure. Built
 * BEFORE the fork, so the child does nothing but `execve` it. */
char **vitrin_a11y_bus_compose_env(const struct vitrin_shim *s);
void vitrin_a11y_bus_free_env(char **envp);

/* main.c's SIGCHLD handler reaped `pid`; if it is the daemon, record its
 * death and stop pumping a connection that has lost its server. Returns true
 * when `pid` was the daemon. */
bool vitrin_a11y_bus_daemon_exited(struct vitrin_shim *s, pid_t pid, int status);

/* Run the bus connection until it has nothing left to do, then re-arm the
 * event-loop interest and the timer from what sd-bus wants next. Called from
 * the loop's own callbacks and by anything that queued an outgoing message. */
void vitrin_a11y_bus_pump(struct vitrin_shim *s);

/* The shim's bus connection's descriptor, or -1 when there is none: main.c
 * asserts it close-on-exec before forking the app. */
int vitrin_a11y_bus_fd(const struct vitrin_shim *s);

/* Close the connection and SIGTERM the daemon, after the app is gone; the
 * wait for it is vitrin_a11y_bus_reap, which runs after the core link is
 * closed so a dying daemon can never delay the close the core observes.
 * Idempotent. The socket node is NOT
 * unlinked, for designation.sock's reason: the app may have replaced it with
 * anything, and resolving that name again is what teardown must not do. The
 * next shim's probe knows a stale node when it sees one. */
void vitrin_a11y_bus_finish(struct vitrin_shim *s);

/* Wait for the daemon vitrin_a11y_bus_finish signalled (a ~2 s grace, then
 * SIGKILL), so the shim never exits leaving it behind. Runs last in main.c's
 * teardown, after the core link is closed. Idempotent. */
void vitrin_a11y_bus_reap(struct vitrin_shim *s);

#endif /* VITRIN_A11Y_BUS_H */
