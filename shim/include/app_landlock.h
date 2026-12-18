/* app_landlock.h -- the second Landlock domain, around the app (P2.6.11, #335).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * WHAT IT CLOSES. A realm's first Landlock domain is `vitrin-realm-init`'s
 * (P2.6.3, `crates/vitrin-realm-init/src/landlock.rs`). It is entered before
 * the shim's `execve`, so it cannot tell the shim from the app the shim later
 * forks, and it grants the realm's runtime directory (`/run/vitrin`) the whole
 * `WRITE_TREE` set because the shim must bind its sockets there. Inside one
 * realm the shim and the app are one uid in a single-id map, so mode bits
 * cannot separate them either. The published residual was therefore: the app
 * can `unlink` and rebind any socket in `/run/vitrin` -- `wayland-0`,
 * `designation.sock`, and the reserved accessibility-bus path P2.1.3 binds.
 *
 * The shim CAN tell itself from the app, because it is the process that forks
 * the app. So this domain is built by the shim, after it has bound its own
 * sockets, and entered by the forked child immediately before `execv`. The app
 * and every descendant of it inherit it; the shim itself never enters it.
 *
 * WHAT IT IS. A ruleset that handles exactly three rights --
 * `REMOVE_FILE`, `MAKE_SOCK` and (from rung 2) `REFER` -- and grants them
 * beneath the realm's OTHER writable hierarchies, the ones the core names with
 * `--app-landlock-keep`. Landlock is an allow-list: a handled right with no
 * rule is denied. The runtime directory is in no rule, so beneath it the app
 * loses exactly those three and keeps everything else the first domain gives
 * it. Nested domains intersect, so this can only subtract.
 *
 * What the three cost the app, stated rather than implied: beneath its own
 * `$XDG_RUNTIME_DIR` it can no longer delete a file, rename one (a rename
 * removes the source entry), move anything in or out, or bind a socket. It can
 * still connect to every socket there (`RESOLVE_UNIX` is not handled here), and
 * still create directories, regular files, FIFOs and symlinks and write them.
 *
 * WHAT IT IS NOT. Not a general app sandbox: every other right is the first
 * domain's business, and this one leaves it alone.
 *
 * ASYNC-SIGNAL SAFETY. Everything that allocates, opens paths or logs happens
 * in the parent, in `vitrin_app_landlock_prepare`, before the fork. The child
 * calls only `vitrin_app_landlock_enter`: one `prctl` and one syscall. */
#ifndef VITRIN_APP_LANDLOCK_H
#define VITRIN_APP_LANDLOCK_H

#include <stdbool.h>
#include <stdint.h>

struct vitrin_shim;

/* How many `--app-landlock-keep` hierarchies one shim accepts. The core passes
 * three; a request for more is refused rather than truncated, because a
 * dropped keep would be a hierarchy the app silently lost rights on. */
#define VITRIN_APP_LANDLOCK_MAX_KEEPS 8

/* The highest rung this build knows. The same number as
 * `vitrin_realm_init::LANDLOCK_BUILD_MAX_RUNG`; `cargo xtask isolation-matrix`
 * reads both and refuses to emit when they differ. */
#define VITRIN_APP_LANDLOCK_BUILD_MAX_RUNG 9

/* What the core asked for, from argv. `requested == false` (no
 * `--app-landlock`) means the shim enters no second domain: the shim outside a
 * realm, `--isolation=off`, `--landlock=off`, and the `--app-landlock=off`
 * positive control all arrive here. `cap == 0` is `highest`; otherwise
 * `abi:N`, the session's own `--landlock=abi:N`, so a capped session builds
 * both domains at the same rung. */
struct vitrin_app_landlock_config {
	bool requested;
	unsigned cap;
	const char *keeps[VITRIN_APP_LANDLOCK_MAX_KEEPS];
	int keep_count;
};

/* What was built. `ruleset_fd` is -1 when nothing was asked for. */
struct vitrin_app_landlock {
	int ruleset_fd;
	unsigned rung;
	unsigned kernel_abi;
};

/* Parse one `--app-landlock=MODE` value (`highest` or `abi:N`, N in
 * 1..=VITRIN_APP_LANDLOCK_BUILD_MAX_RUNG). False on anything else. */
bool vitrin_app_landlock_parse_mode(struct vitrin_app_landlock_config *cfg, const char *mode);

/* Record one `--app-landlock-keep=PATH`. False when the path is not absolute
 * or the table is full. */
bool vitrin_app_landlock_add_keep(struct vitrin_app_landlock_config *cfg, const char *path);

/* The `handled_access_fs` mask this domain asks for at `rung`. Parsed by
 * `cargo xtask isolation-matrix` -- keep the `if (rung >= N)` shape. */
uint64_t vitrin_app_landlock_handled(unsigned rung);

/* Build the ruleset in the parent. Called after every socket the shim owns in
 * the runtime directory is bound and before the fork. A no-op returning true
 * when nothing was requested. Fails closed: false means the app must not be
 * spawned, and the reason has been logged. */
bool vitrin_app_landlock_prepare(struct vitrin_shim *s);

/* Enter the domain. In the forked child, between `fork` and `execv`, and
 * async-signal-safe. Returns 0, or the errno that stopped it. */
int vitrin_app_landlock_enter(int ruleset_fd);

/* Close the parent's copy of the ruleset descriptor after the fork. */
void vitrin_app_landlock_release(struct vitrin_shim *s);

#endif
