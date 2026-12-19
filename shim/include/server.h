/* server.h -- shared state and phase prototypes for the Vitrin OS Wayland
 * shim (P1.6.1 skeleton, P1.6.2 upstream link).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * The shim is a tiny wlroots headless-backend compositor that serves exactly
 * one app over one private Wayland socket. It never touches real hardware --
 * the trusted core owns the screen. What it composites, it forwards up to
 * the core over the socketpair it inherited at fork (upstream.h), and the
 * core's frame-done answers are what pace the app.
 *
 * Structural prior art: cage (kiosk compositor) and tinywl, adapted to the
 * wlroots 0.19 API. See docs/plan/01-phase-1-mvp.md (E6, D3, D11).
 */
#ifndef VITRIN_SERVER_H
#define VITRIN_SERVER_H

#include <stdbool.h>
#include <stdint.h>
#include <sys/types.h> /* pid_t (the app child, spawned by main.c) */

#include <wayland-server-core.h>

#include "ledger.h"
#include "app_landlock.h"
#include "a11y.h"
#include "a11y_bus.h"
#include "clipboard.h"
#include "constraint.h"
#include "designation.h"
#include "idle.h"
#include "seat.h"
#include "semantic.h"
#include "upstream.h"

/* Forward-declare the wlroots types we hold pointers to, so this header
 * stays cheap to include and does not force -DWLR_USE_UNSTABLE on its
 * consumers that only need the struct layout. */
struct wlr_backend;
struct wlr_renderer;
struct wlr_allocator;
struct wlr_output;
struct wlr_output_layout;
struct wlr_scene;
struct wlr_scene_output;
struct wlr_scene_output_layout;
struct wlr_compositor;
struct wlr_xdg_shell;
struct wlr_seat;
struct wlr_xdg_decoration_manager_v1;

struct vitrin_config {
	/* Resolved socket name: --socket NAME > $WAYLAND_DISPLAY > "vitrin-shim-0". */
	const char *socket_name;
	/* Advertise linux-dmabuf-v1 (D3: shm is the mandatory v0 path; dmabuf is
	 * an opt-in, kept out of the default global set). */
	bool dmabuf;
	/* Run with no core connection at all (--no-upstream). Development and
	 * the P1.6.1 globals acceptance test only: with no core there is nobody
	 * to forward frames to and nobody to pace the app, so the shim falls
	 * back to pacing it locally. Holding fd 3 is what makes a process this
	 * realm's shim, so refusing to start without it is the default. */
	bool standalone;
	/* Headless output size. Defaults to 1280x720 and is OVERWRITTEN by the
	 * core's `configure` whenever there is an upstream link -- the realm-view
	 * geometry is the core's to decide, not this process's. */
	int width, height;
	/* Also write the globals ledger (ledger.h) to this path, one record per
	 * line with no log prefix. NULL = shim log only. */
	const char *globals_log;
	/* Also write the accessibility collector's mirror (a11y.h) to this
	 * path at every push. NULL = off. A diagnostic, like globals_log. */
	const char *a11y_mirror;
	/* Run without the accessibility bridge (P2.5.5): `--no-a11y`, or
	 * VITRIN_SHIM_A11Y=off by the same rule as the two above, which is how
	 * a real-core gate asks for it. No realm bus, no AT-SPI2 collector, so
	 * a tree the core receives can only be the app's own. The app still
	 * loses every inherited bus address: switching the bridge off never
	 * hands the app the host's session bus instead. */
	bool a11y_off;
	/* Advertise the probe catalogue: interfaces the shim does NOT implement,
	 * offered purely so that an app's demand for one becomes an observable
	 * `wl_registry.bind`. A DIAGNOSTIC MODE -- it lies to the client, so it
	 * is off by default and announced loudly when on (ledger.h). */
	bool probe_globals;
	/* Restrict the probe catalogue to this comma-separated list of interface
	 * names, or NULL for all of it. This is what turns the ledger from "what
	 * did the app ask for" into "which of those did it actually NEED": a
	 * whole-catalogue run answers the first question, and bisecting with this
	 * answers the second, without recompiling and without adding anything to
	 * the real global set on a guess. */
	const char *probe_filter;
	/* The app command the core conveyed after `--` (the P1.5.4 / #103 argv
	 * contract: `<shim> [shim-args] -- <app> <app-args>`): the program this
	 * shim forks and execs once its session is up (#104). Points into main()'s
	 * argv -- `argv[argc]` is a guaranteed NULL, so `app_argv` is already the
	 * NULL-terminated vector execv wants; not owned. NULL = spawn nothing (no
	 * `--`, or an empty tail: --no-upstream dev mode and the globals/upstream
	 * acceptance tests run the shim with no app). */
	char **app_argv;
	int app_argc;
	/* The second Landlock domain the app enters (P2.6.11, app_landlock.h):
	 * `--app-landlock=MODE` and each `--app-landlock-keep=PATH`. Only the core
	 * passes these, and only for a confined realm; absent, the app enters no
	 * second domain. */
	struct vitrin_app_landlock_config app_landlock;
};

struct vitrin_shim {
	struct vitrin_config cfg;

	/* The app child (main.c app-spawn, #104): the pid of the forked app, or
	 * -1 when none was spawned. The SIGCHLD handler reaps it and brings the
	 * realm down when it exits (one shim, one app, one universe); SIGTERM/SIGINT
	 * teardown SIGTERMs and reaps it first, so killing the shim never orphans
	 * the app (P1.5.2 verification). */
	pid_t app_pid;

	/* The ruleset the app's second domain is built from (P2.6.11), prepared
	 * in the parent before the fork and entered by the child before execv.
	 * `ruleset_fd` is -1 when none was asked for, and again once the fork has
	 * happened and the parent has closed its copy. */
	struct vitrin_app_landlock app_domain;

	/* Phase A0 -- the core link (upstream.c/wire.c). Opened before any
	 * wlroots object exists, because its `configure` sizes everything. */
	struct vitrin_upstream up;

	/* The "globals touched" ledger (P1.6.4, ledger.h): what the app was
	 * offered, what it bound, and -- via the probe catalogue -- what it
	 * wanted that the v0 set does not provide. Armed before the socket is
	 * bound, because all the interesting traffic is a client's first
	 * roundtrip. */
	struct vitrin_ledger ledger;

	/* The per-realm designation relay (P2.6.7, designation.h): the
	 * `designation.sock` listener, the one held app connection, and the
	 * retry timer. Brought up right after the ledger and before the Wayland
	 * socket is bound, so a designation the core batched behind `configure`
	 * meets an initialised relay. Nothing here speaks upstream at all: the
	 * flow is core -> shim -> app only, and the socket accepts nothing. */
	struct vitrin_designation designation;

	/* The private accessibility bus (P2.1.3, a11y_bus.h): the `a11y-bus`
	 * socket, the `dbus-daemon` serving it, and the shim's own connection,
	 * on which it is the realm's accessibility registry. Brought up after
	 * the designation relay and before the app is forked, because the app's
	 * environment is composed from its address and its names must be the
	 * shim's before the app can ask for them. */
	struct vitrin_a11y_bus a11y_bus;

	/* The AT-SPI2 collector (P2.1.4, a11y.h): the live mirror of the app's
	 * accessible tree, kept over a11y_bus's connection. */
	struct vitrin_a11y a11y;

	/* Phase A -- core. */
	struct wl_display *display;
	struct wl_event_loop *loop;
	struct wlr_backend *backend;
	struct wlr_renderer *renderer;
	struct wlr_allocator *allocator;

	/* Phase B -- protocol globals. */
	struct wlr_compositor *compositor;
	struct wlr_xdg_shell *xdg_shell;
	struct wlr_seat *seat;
	/* Virtual-seat input replay (P1.6.3, seat.h): the dynamic keymap and
	 * the pointer/keyboard state the core's `vitrin_shim_seat` events are
	 * replayed through. Lives beside the `wl_seat` it drives. */
	struct vitrin_seat_replay replay;
	/* The cross-realm clipboard's shim half (WS-E.2.1, clipboard.h): the
	 * `request_set_selection` listener that makes the app's own clipboard
	 * work, plus the two directions the CORE drives. Nothing here ever
	 * speaks upstream unasked. */
	struct vitrin_clipboard clipboard;
	/* Pointer constraints (WS-E.4.2, constraint.h): the
	 * `zwp_pointer_constraints_v1` global, the one constraint being relayed,
	 * and the serial it was asked under. Like the clipboard, nothing here
	 * ever speaks upstream unasked -- an ask is sent because the APP created
	 * a lock, and the verdict comes back on the core's own schedule. */
	struct vitrin_constraint constraint;
	/* Idle inhibition (D-042, idle.h): the
	 * `zwp_idle_inhibit_manager_v1` global, how many inhibitor objects the
	 * app is holding, and whether the core has been told. Like the
	 * constraint above, nothing here ever speaks upstream unasked -- an ask
	 * is sent because the APP created an inhibitor, and there is no verdict
	 * to wait for because `zwp_idle_inhibitor_v1` defines no events. */
	struct vitrin_idle idle;
	/* The native tree (P2.5.2, semantic.h): the `vitrin_semantic_manager_v1`
	 * global, each wl_surface's double-buffered tree, and the copy of the
	 * tree last relayed. Unlike the relays above, what it sends upstream is
	 * the app's own description of itself, checked, as `push_tree`. */
	struct vitrin_semantic semantic;
	struct wlr_xdg_decoration_manager_v1 *xdg_decoration;
	struct wl_listener new_deco; /* xdg_decoration.new_toplevel_decoration */

	/* Phase C -- output + scene. */
	struct wlr_output *output;
	struct wlr_output_layout *layout;
	struct wlr_scene *scene;
	struct wlr_scene_output *scene_output;
	struct wlr_scene_output_layout *scene_layout;
	struct wl_listener frame;   /* output.frame */
	struct wl_listener destroy; /* output.destroy */

	/* Phase D -- the app's window. `xdg_wired` records that the listeners
	 * below were actually attached: bring-up can fail between creating the
	 * xdg_shell global (phase B) and attaching to it (phase D), and teardown
	 * must not `wl_list_remove` a link that was never inserted. Both are
	 * attached together in `vitrin_setup_xdg`, so one flag covers both. */
	bool xdg_wired;
	struct wl_listener new_toplevel; /* xdg_shell.new_toplevel */
	struct wl_listener new_popup;    /* xdg_shell.new_popup */
	/* Every live `struct vitrin_toplevel`, so a re-sent `configure` can
	 * re-size all of them (`vitrin_output_resize`). Kept here rather than
	 * walked out of the scene graph because the record this needs is ours,
	 * not wlroots'. Initialized in `vitrin_setup_xdg`; a toplevel links
	 * itself in at creation and unlinks in its destroy handler. */
	struct wl_list toplevels;
};

/* The directory the realm's mount namespace presents its runtime dir at
 * (`crates/vitrin-realm-init`'s IN_REALM_RUNTIME_DIR). `tier=in-realm` in a
 * socket's log record means the socket's directory is EXACTLY this string --
 * no normalisation of trailing slashes or `..`, because the core passes the
 * constant and anything else is, by definition, not the constant. */
#define VITRIN_IN_REALM_RUNTIME_DIR "/run/vitrin"

/* Where a socket the shim binds beside its Wayland socket goes (server.c):
 * the Wayland socket's own directory when its name is absolute (the core's
 * spelling), else `$XDG_RUNTIME_DIR`. Writes `<dir>/<name>` into `out` and
 * reports whether `<dir>` is exactly `VITRIN_IN_REALM_RUNTIME_DIR`. False,
 * with the reason logged under `who`, when there is no directory to put it in
 * or the path does not fit `sun_path`. Shared by designation.sock and the
 * accessibility bus, so the two names cannot come to live in different
 * places. */
bool vitrin_runtime_sibling(const struct vitrin_shim *s, const char *who, const char *name,
	char *out, size_t cap, bool *in_realm);

/* Phase A (server.c): wl_display, event loop, headless backend, renderer,
 * allocator, and the single wl_shm global. */
bool vitrin_backend_bringup(struct vitrin_shim *s);

/* Phase B (globals.c): every protocol global except wl_shm/wl_output, plus
 * the decoration listener that declines server-side decorations. */
bool vitrin_create_globals(struct vitrin_shim *s);

/* Phase C (output.c): one headless output, its wl_output global, the
 * scene<->output-layout wiring, and the frame loop that forwards upstream. */
bool vitrin_setup_output(struct vitrin_shim *s);

/* **Live resize** (WS-E.1.4): the core re-sent `configure` with a new realm
 * view size. Re-modes the headless output and re-configures every live
 * toplevel to the new view, so the app answers with a buffer of that size.
 *
 * Until the core served `layout_arrange` it never re-sent `configure` at all,
 * and this shim logged the event and letterboxed -- which the IDL explicitly
 * permits a version-1 core to do. It is no longer enough: `set_fullscreen`
 * means "the realm's view size tracks the output's", and a shim that ignored
 * the message would make that verb silently do less than its name.
 *
 * Safe before the output exists (bring-up order) and safe with no toplevels
 * mapped: both are no-ops. `false` means the output commit failed and the
 * shim kept its old mode -- reported, never fatal, because a failed re-mode
 * leaves a working session at the previous size. */
bool vitrin_output_resize(struct vitrin_shim *s, uint32_t width, uint32_t height);

/* Re-configure every live toplevel to the current `cfg` view size. Called by
 * `vitrin_output_resize` after the output is re-moded; separate so the
 * single-maximized layout rule stays in xdg.c, which owns it. */
void vitrin_xdg_reconfigure_all(struct vitrin_shim *s);

/* Re-assert keyboard focus on the realm's front window. Called by seat.c when
 * a keyboard grab ends -- the same shape as the call above: a mechanism-level
 * event asking window policy to re-apply itself, so the policy itself stays in
 * xdg.c. It is needed because an app's open menu holds an `xdg_popup.grab` and
 * every focus change the shim makes while one is live is silently deferred by
 * wlroots; without a re-assert the window the keyboard was handed to would
 * stay untypable for the rest of the session (issue #268). Safe before phase D
 * has run and safe with no window mapped: both are handled inside. */
void vitrin_xdg_refocus(struct vitrin_shim *s);

/* The front toplevel's wl_surface -- the most recently focused toplevel that
 * is still mapped, the one `activated` and the keyboard go to -- or NULL when
 * none is mapped (xdg.c). The native tree relays this surface's tree and no
 * other (semantic.h). */
struct wlr_surface *vitrin_xdg_front_surface(struct vitrin_shim *s);

/* Phase D (xdg.c): the app's toplevel -> scene wiring and the
 * single-maximized layout. */
bool vitrin_setup_xdg(struct vitrin_shim *s);

/* Phase E (server.c): tear everything down (idempotent). */
void vitrin_shim_finish(struct vitrin_shim *s);

#endif /* VITRIN_SERVER_H */
