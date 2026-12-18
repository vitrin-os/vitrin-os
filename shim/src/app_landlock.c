/* app_landlock.c -- the second Landlock domain, around the app (P2.6.11, #335).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * See app_landlock.h for what this closes and what it costs. This file is the
 * mechanism: three raw syscalls, two structs, and the rung arithmetic. It
 * follows `crates/vitrin-realm-init/src/landlock.rs` rather than inventing a
 * second vocabulary -- the bit values, the syscall numbers and the rung
 * planning are that file's, and `cargo xtask isolation-matrix` parses both
 * files and refuses to emit when a bit value here differs from the one there.
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

#include <wlr/util/log.h>

#include "app_landlock.h"
#include "ledger.h"
#include "server.h"

/* Generic syscall numbers, uniform across architectures (they arrived in 5.13
 * through the generic table). Spelled here when the libc headers predate
 * them, exactly as `landlock.rs` spells them for the helper. */
#ifndef SYS_landlock_create_ruleset
#define SYS_landlock_create_ruleset 444
#endif
#ifndef SYS_landlock_add_rule
#define SYS_landlock_add_rule 445
#endif
#ifndef SYS_landlock_restrict_self
#define SYS_landlock_restrict_self 446
#endif

/* With a NULL attribute and a zero size, a pure ABI query. */
#define APP_LL_CREATE_RULESET_VERSION 1u
/* `LANDLOCK_RULE_PATH_BENEATH`. */
#define APP_LL_RULE_PATH_BENEATH 1

/* The three rights this domain handles, by the rung that introduced them.
 * Same bit positions as `landlock.rs`'s `REMOVE_FILE`, `MAKE_SOCK`, `REFER`;
 * the generator cross-checks every one of them. */
#define APP_LL_REMOVE_FILE (UINT64_C(1) << 5)
#define APP_LL_MAKE_SOCK (UINT64_C(1) << 9)
#define APP_LL_REFER (UINT64_C(1) << 13)

/* `struct landlock_ruleset_attr`, cut to its first field. The kernel accepts
 * a shorter struct than its own and zero-fills the rest, so this one size is
 * legal at every ABI -- and it is the honest size, because this domain asks
 * for nothing in `handled_access_net` or `scoped`. */
struct app_ll_ruleset_attr {
	uint64_t handled_access_fs;
};

/* `struct landlock_path_beneath_attr`, which the kernel declares packed: 12
 * bytes, not 16. */
struct app_ll_path_beneath_attr {
	uint64_t allowed_access;
	int32_t parent_fd;
} __attribute__((packed));

/* The ladder, as small as it is.
 *
 * `REMOVE_FILE` and `MAKE_SOCK` are rung-1 rights, so every rung withholds
 * them from the runtime directory: unlinking, renaming over and binding a
 * socket are refused at every rung this build can ask for.
 *
 * `REFER` is rung 2's, and its absence is not a weakening. A domain whose
 * ruleset does not handle `REFER` denies every cross-directory `rename(2)` and
 * `link(2)` outright, so at rung 1 this domain is STRICTER -- exactly as the
 * realm's own rung-1 domain is (`landlock.rs`, "What rung N is not"). Handling
 * it from rung 2 is what lets the app keep reparenting inside the hierarchies
 * this domain grants, while still refusing a move into or out of the runtime
 * directory.
 *
 * No rung above 2 changes this mask, and `cargo xtask isolation-matrix`
 * renders that flatness from this function rather than from a sentence. Keep
 * the `if (rung >= N)` shape: it is what the generator parses. */
uint64_t vitrin_app_landlock_handled(unsigned rung) {
	uint64_t mask = APP_LL_REMOVE_FILE | APP_LL_MAKE_SOCK;
	if (rung >= 2) {
		mask |= APP_LL_REFER;
	}
	return mask;
}

bool vitrin_app_landlock_parse_mode(struct vitrin_app_landlock_config *cfg, const char *mode) {
	if (strcmp(mode, "highest") == 0) {
		cfg->requested = true;
		cfg->cap = 0;
		return true;
	}
	if (strncmp(mode, "abi:", 4) == 0) {
		char *end = NULL;
		errno = 0;
		unsigned long n = strtoul(mode + 4, &end, 10);
		if (errno != 0 || end == mode + 4 || *end != '\0' || n < 1 ||
				n > VITRIN_APP_LANDLOCK_BUILD_MAX_RUNG) {
			return false;
		}
		cfg->requested = true;
		cfg->cap = (unsigned)n;
		return true;
	}
	return false;
}

bool vitrin_app_landlock_add_keep(struct vitrin_app_landlock_config *cfg, const char *path) {
	if (path[0] != '/' || cfg->keep_count >= VITRIN_APP_LANDLOCK_MAX_KEEPS) {
		return false;
	}
	cfg->keeps[cfg->keep_count++] = path;
	return true;
}

/* The directory this domain withholds the three rights from: the one the
 * shim's own sockets live in. The Wayland socket's directory when its name is
 * absolute (a realm: `/run/vitrin/wayland-0`), else `$XDG_RUNTIME_DIR`, which
 * is where libwayland resolves a relative name -- the same rule designation.c
 * uses to put `designation.sock` beside it. Resolved, so the containment
 * check below compares real paths rather than spellings. */
static bool protected_dir(const struct vitrin_shim *s, char out[PATH_MAX]) {
	const char *sock = s->cfg.socket_name;
	char dir[PATH_MAX];
	if (sock != NULL && sock[0] == '/') {
		const char *slash = strrchr(sock, '/');
		size_t len = slash == sock ? 1 : (size_t)(slash - sock);
		if (len >= sizeof(dir)) {
			return false;
		}
		memcpy(dir, sock, len);
		dir[len] = '\0';
	} else {
		const char *runtime = getenv("XDG_RUNTIME_DIR");
		if (runtime == NULL || runtime[0] == '\0' ||
				snprintf(dir, sizeof(dir), "%s", runtime) >= (int)sizeof(dir)) {
			return false;
		}
	}
	return realpath(dir, out) != NULL;
}

/* Is `inner` the directory `outer` or beneath it? Both resolved. */
static bool is_within(const char *inner, const char *outer) {
	size_t n = strlen(outer);
	if (strcmp(outer, "/") == 0) {
		return true;
	}
	return strncmp(inner, outer, n) == 0 && (inner[n] == '\0' || inner[n] == '/');
}

bool vitrin_app_landlock_prepare(struct vitrin_shim *s) {
	const struct vitrin_app_landlock_config *cfg = &s->cfg.app_landlock;
	s->app_domain.ruleset_fd = -1;
	s->app_domain.rung = 0;
	s->app_domain.kernel_abi = 0;
	if (!cfg->requested) {
		vitrin_ledger_app_domain(s, NULL, NULL);
		return true;
	}

	char withheld[PATH_MAX];
	if (!protected_dir(s, withheld)) {
		wlr_log(WLR_ERROR,
			"app-domain: cannot resolve the directory the shim's sockets live in "
			"(%s); refusing to spawn the app without the domain that protects them",
			strerror(errno));
		return false;
	}
	/* Each kept hierarchy must exist and must not contain, or sit inside, the
	 * directory being protected: a keep at or above `/run/vitrin` would grant
	 * the three rights straight back to it, and the domain would protect
	 * nothing while the ledger said it did. */
	char resolved[VITRIN_APP_LANDLOCK_MAX_KEEPS][PATH_MAX];
	for (int i = 0; i < cfg->keep_count; i++) {
		if (realpath(cfg->keeps[i], resolved[i]) == NULL) {
			wlr_log(WLR_ERROR, "app-domain: kept hierarchy %s does not resolve (%s)",
				cfg->keeps[i], strerror(errno));
			return false;
		}
		if (is_within(withheld, resolved[i]) || is_within(resolved[i], withheld)) {
			wlr_log(WLR_ERROR,
				"app-domain: kept hierarchy %s overlaps the protected directory %s; "
				"the domain would grant back exactly what it exists to withhold",
				resolved[i], withheld);
			return false;
		}
	}

	long abi = syscall(SYS_landlock_create_ruleset, NULL, (size_t)0, APP_LL_CREATE_RULESET_VERSION);
	if (abi < 1) {
		wlr_log(WLR_ERROR,
			"app-domain: the kernel answered the Landlock ABI query with %ld (%s); "
			"refusing to spawn the app unconfined by its second domain",
			abi, strerror(errno));
		return false;
	}
	/* `plan_rung`'s arithmetic, in the same order: the kernel's ABI, clamped
	 * to this build's ceiling, then lowered to the session's cap if it set
	 * one. A cap above the kernel's ABI does not raise anything. */
	unsigned rung = (unsigned)abi;
	if (rung > VITRIN_APP_LANDLOCK_BUILD_MAX_RUNG) {
		rung = VITRIN_APP_LANDLOCK_BUILD_MAX_RUNG;
	}
	if (cfg->cap != 0 && cfg->cap < rung) {
		rung = cfg->cap;
	}
	uint64_t handled = vitrin_app_landlock_handled(rung);
	struct app_ll_ruleset_attr attr = {.handled_access_fs = handled};
	int fd = (int)syscall(SYS_landlock_create_ruleset, &attr, sizeof(attr), 0u);
	if (fd < 0) {
		wlr_log(WLR_ERROR, "app-domain: landlock_create_ruleset at rung %u failed: %s", rung,
			strerror(errno));
		return false;
	}
	for (int i = 0; i < cfg->keep_count; i++) {
		int dir = open(resolved[i], O_PATH | O_CLOEXEC);
		if (dir < 0) {
			wlr_log(WLR_ERROR, "app-domain: cannot open kept hierarchy %s: %s", resolved[i],
				strerror(errno));
			close(fd);
			return false;
		}
		struct app_ll_path_beneath_attr rule = {
			.allowed_access = handled,
			.parent_fd = dir,
		};
		long rc = syscall(SYS_landlock_add_rule, fd, APP_LL_RULE_PATH_BENEATH, &rule, 0u);
		int e = errno;
		close(dir);
		if (rc != 0) {
			wlr_log(WLR_ERROR, "app-domain: landlock_add_rule on %s failed: %s", resolved[i],
				strerror(e));
			close(fd);
			return false;
		}
	}

	s->app_domain.ruleset_fd = fd;
	s->app_domain.rung = rung;
	s->app_domain.kernel_abi = (unsigned)abi;

	char keeps[VITRIN_APP_LANDLOCK_MAX_KEEPS * (PATH_MAX + 1)];
	size_t used = 0;
	keeps[0] = '\0';
	for (int i = 0; i < cfg->keep_count; i++) {
		int n = snprintf(keeps + used, sizeof(keeps) - used, "%s%s", i ? "," : "", resolved[i]);
		if (n < 0 || (size_t)n >= sizeof(keeps) - used) {
			break;
		}
		used += (size_t)n;
	}
	vitrin_ledger_app_domain(s, withheld, keeps);
	return true;
}

int vitrin_app_landlock_enter(int ruleset_fd) {
	if (ruleset_fd < 0) {
		return 0;
	}
	/* Already set by `vitrin-realm-init` (K10) and inherited; set again
	 * because `landlock_restrict_self` refuses without it and this function
	 * should not depend on who exec'd the shim. */
	if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) {
		return errno;
	}
	if (syscall(SYS_landlock_restrict_self, ruleset_fd, 0u) != 0) {
		return errno;
	}
	return 0;
}

void vitrin_app_landlock_release(struct vitrin_shim *s) {
	if (s->app_domain.ruleset_fd >= 0) {
		close(s->app_domain.ruleset_fd);
		s->app_domain.ruleset_fd = -1;
	}
}
