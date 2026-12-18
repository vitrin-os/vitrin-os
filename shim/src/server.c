/* server.c -- Phase A (core bring-up) and Phase E (teardown).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * Stands up the wl_display, its event loop, the headless backend, the
 * renderer/allocator, and the single wl_shm global. Headless is chosen
 * explicitly (not wlr_backend_autocreate) so the shim can never grab a DRM
 * device or a seat -- the trusted core owns the real screen.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <wayland-server-core.h>

#include <wlr/backend.h>
#include <wlr/backend/headless.h>
#include <wlr/render/allocator.h>
#include <wlr/render/wlr_renderer.h>
#include <wlr/types/wlr_scene.h>
#include <wlr/util/log.h>

#include "ledger.h"
#include "clipboard.h"
#include "constraint.h"
#include "idle.h"
#include "server.h"
#include "upstream.h"

/* The runtime-dir sibling rule, shared by every socket the shim binds beside
 * its Wayland socket (designation.sock, a11y-bus). Moved here from
 * designation.c unchanged in substance when the accessibility bus became the
 * second user of it, so one function decides where both names live. */
bool vitrin_runtime_sibling(const struct vitrin_shim *s, const char *who, const char *name,
		char *out, size_t cap, bool *in_realm) {
	const char *sock = s->cfg.socket_name;
	char dir[108]; /* sizeof(sun_path) */

	if (sock != NULL && sock[0] == '/') {
		/* An absolute socket name (the core's `WAYLAND_DISPLAY`, or an
		 * absolute `--socket`; parse_args folds both into cfg): dirname of it. The
		 * corner where the socket lives in `/` itself gives dir "/", which
		 * the join below handles without producing "//". */
		const char *slash = strrchr(sock, '/');
		size_t dirlen = (size_t)(slash - sock);
		if (dirlen == 0) {
			dirlen = 1; /* "/" */
		}
		if (dirlen >= sizeof(dir)) {
			wlr_log(WLR_ERROR,
				"%s: the Wayland socket's directory is longer than an "
				"AF_UNIX path allows, so %s cannot live beside it",
				who, name);
			return false;
		}
		memcpy(dir, sock, dirlen);
		dir[dirlen] = '\0';
	} else {
		/* Relative `--socket` (what the acceptance scripts pass, and what
		 * libwayland resolves under $XDG_RUNTIME_DIR): the same directory.
		 * Neither available means there is nowhere to bind; libwayland is
		 * about to fail the Wayland bind for the same reason, so failing here
		 * first, with the reason named, costs nothing. */
		const char *runtime = getenv("XDG_RUNTIME_DIR");
		if (runtime == NULL || runtime[0] == '\0') {
			wlr_log(WLR_ERROR,
				"%s: the Wayland socket name '%s' is relative and "
				"XDG_RUNTIME_DIR is unset, so there is no directory to bind %s in "
				"(libwayland would refuse the Wayland socket for the same reason)",
				who, sock != NULL ? sock : "(null)", name);
			return false;
		}
		if (snprintf(dir, sizeof(dir), "%s", runtime) >= (int)sizeof(dir)) {
			wlr_log(WLR_ERROR,
				"%s: XDG_RUNTIME_DIR is longer than an AF_UNIX path allows", who);
			return false;
		}
	}

	int n = snprintf(out, cap, "%s%s%s", dir, strcmp(dir, "/") == 0 ? "" : "/", name);
	if (n < 0 || (size_t)n >= cap) {
		/* ENAMETOOLONG. Reachable at `--isolation=off`, where the runtime dir
		 * is `$XDG_RUNTIME_DIR/vitrin-0/<realm_id>` and a 64-byte realm id
		 * under a seven-digit uid (`/run/user/1000000/...`) is one byte past
		 * what the 108-byte `sun_path` holds. Fatal with
		 * the remedy named, never served from a shorter name the app would
		 * not look for. */
		wlr_log(WLR_ERROR,
			"%s: %s/%s does not fit an AF_UNIX path (%zu bytes max). "
			"This happens at --isolation=off with a long realm id under a long "
			"runtime dir; the remedy is --isolation=default, where the path is "
			"the constant %s/%s",
			who, dir, name, cap - 1, VITRIN_IN_REALM_RUNTIME_DIR, name);
		return false;
	}
	*in_realm = strcmp(dir, VITRIN_IN_REALM_RUNTIME_DIR) == 0;
	return true;
}

bool vitrin_backend_bringup(struct vitrin_shim *s) {
	s->display = wl_display_create();
	if (s->display == NULL) {
		return false;
	}
	/* In wlroots 0.19 the backend is fed the event loop, not the display. */
	s->loop = wl_display_get_event_loop(s->display);

	s->backend = wlr_headless_backend_create(s->loop);
	if (s->backend == NULL) {
		wlr_log(WLR_ERROR, "failed to create headless backend");
		return false;
	}

	s->renderer = wlr_renderer_autocreate(s->backend);
	if (s->renderer == NULL) {
		wlr_log(WLR_ERROR, "failed to create renderer");
		return false;
	}

	s->allocator = wlr_allocator_autocreate(s->backend, s->renderer);
	if (s->allocator == NULL) {
		wlr_log(WLR_ERROR, "failed to create allocator");
		return false;
	}

	/* wl_shm ONLY. wlr_renderer_init_wl_display would additionally advertise
	 * linux-dmabuf and legacy wl_drm globals, which would violate the exact
	 * v0 global contract (dmabuf is opt-in via --dmabuf in globals.c). */
	if (!wlr_renderer_init_wl_shm(s->renderer, s->display)) {
		wlr_log(WLR_ERROR, "wlr_renderer_init_wl_shm failed");
		return false;
	}

	return true;
}

void vitrin_shim_finish(struct vitrin_shim *s) {
	/* wl_display_destroy frees display-owned state -- clients, the wl_shm /
	 * wl_output / xdg_shell / seat / decoration globals, the output layout,
	 * and (via the event loop it owns) the headless backend and its outputs,
	 * which is why we must NOT call wlr_backend_destroy ourselves (backend.h:
	 * "Normally called automatically when the event loop is destroyed"). The
	 * outputs' swapchains are released during that teardown, so the renderer
	 * and allocator must still be alive here -- destroy them, and the
	 * standalone scene graph, only afterwards. Every field is NULL-guarded so
	 * the err path in main() can call this after a partial bring-up. */
	/* Detach our decoration listener first: the manager is a display global,
	 * and wlr asserts its new_toplevel_decoration signal has no listeners left
	 * when wl_display_destroy tears it down. (The output.frame/destroy
	 * listeners are removed by output_destroy when the output is destroyed
	 * during wl_display_destroy, so they need no handling here.) */
	if (s->xdg_decoration != NULL) {
		wl_list_remove(&s->new_deco.link);
		s->xdg_decoration = NULL;
	}
	/* Same reasoning for the xdg-shell listeners: xdg_shell is a display
	 * global, and its new_toplevel and new_popup signals must have no
	 * listeners left when wl_display_destroy tears it down. (Per-toplevel and
	 * per-popup listeners are removed by toplevel_destroy/popup_destroy,
	 * which wl_display_destroy_clients triggers.) Gated on `xdg_wired`, not
	 * on the global's existence: bring-up can fail between the two, and
	 * removing a never-inserted link dereferences NULL. */
	if (s->xdg_wired) {
		wl_list_remove(&s->new_toplevel.link);
		wl_list_remove(&s->new_popup.link);
		s->xdg_wired = false;
	}
	/* The virtual keyboard, likewise before the display goes: it is attached
	 * to the seat (a display global) and holds a listener on its own signals
	 * that `wlr_keyboard_finish` asserts is gone. seat.c owns the ordering;
	 * calling it here is what guarantees it runs on every exit path,
	 * including main()'s partial-bring-up one. */
	vitrin_clipboard_finish(s);
	vitrin_constraint_finish(s);
	/* Before `vitrin_upstream_finish` below, deliberately: this one may still
	 * send (an orderly `released`), and the wire has to be open for it. Its
	 * per-inhibitor watchers survive until `wl_display_destroy_clients`
	 * fires them, by which time `announced` is already false -- so nothing
	 * tries to send after the link is gone (idle.c). */
	vitrin_idle_finish(s);
	vitrin_seat_finish(s);
	/* Release the core connection and the frame pool BEFORE the display
	 * goes: the wire's event source belongs to the display's event loop, so
	 * removing it afterwards would touch freed memory. Closing our end also
	 * gives the core its EOF -- the shim-death signal its lifecycle layer
	 * (P1.5.3) reads -- as early as we can honestly send it. */
	vitrin_upstream_finish(s);
	/* The designation relay AFTER the upstream link and BEFORE the display
	 * goes. After the upstream, because the wire is the only thing that hands
	 * this relay a designation, and once its source is gone nothing can
	 * dispatch into a relay that has closed its connection -- the ordering
	 * that would have to be defended otherwise is "a batched frame arrives
	 * between the relay closing and the wire closing", and this makes it
	 * unwritable. Before the display, because the listener, the held
	 * connection and the retry timer are sources on the display's event
	 * loop, and removing them after `wl_display_destroy` would touch freed
	 * memory. It closes descriptors only and never unlinks the node
	 * (designation.h). */
	vitrin_designation_finish(s);
	if (s->display != NULL) {
		wl_display_destroy_clients(s->display);
		/* The globals ledger dumps between the two: its client-destroy
		 * listeners fire during destroy_clients (so dumping earlier would
		 * omit the "the app disconnected" records that are half the point),
		 * while its protocol logger and client-created listener are owned by
		 * the display (so dumping later would touch freed memory). */
		vitrin_ledger_finish(s);
		wl_display_destroy(s->display);
		s->display = NULL;
	}
	/* After the display: every per-surface record went with its surface in
	 * destroy_clients and the global with the display; what is left is the
	 * copy of the last relayed tree. */
	vitrin_semantic_finish(s);
	if (s->scene != NULL) {
		wlr_scene_node_destroy(&s->scene->tree.node);
		s->scene = NULL;
	}
	if (s->allocator != NULL) {
		wlr_allocator_destroy(s->allocator);
		s->allocator = NULL;
	}
	if (s->renderer != NULL) {
		wlr_renderer_destroy(s->renderer);
		s->renderer = NULL;
	}
	/* s->backend was destroyed by wl_display_destroy above; just drop it. */
	s->backend = NULL;
}
