/* a11y_bus_probe.c -- the app-side half of the private accessibility bus
 * acceptance test (P2.1.3, issue #325; tests/acceptance/a11y_private_bus.sh).
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * The shim execs this AS ITS APP (`vitrin-shim ... -- a11y-bus-probe ...`),
 * so what it reads in `environ` is the app's exact composed environment --
 * not a reconstruction of it -- and the bus it reaches is the bus an app
 * reaches. It checks, and prints one `ok`/`FAIL` line per check:
 *
 *   env       Every variable that can name a D-Bus bus names the private bus:
 *             `AT_SPI_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS` are both
 *             present and equal, and no other `DBUS_*` variable survives. No
 *             value anywhere carries the decoy "host" bus's address, which the
 *             script put into the SHIM's environment in three variables.
 *   socket    The address's path is a socket at exactly 0700, owned by this
 *             uid, in `$XDG_RUNTIME_DIR` (the shim's runtime dir).
 *   same-bus  Connecting by each variable reaches one bus: the same
 *             `org.freedesktop.DBus.GetId`, and it is not the decoy's id.
 *   registry  `org.a11y.atspi.Registry` and `org.a11y.Bus` are owned, and
 *             their owner's pid is this process's parent -- the shim.
 *   status    `org.a11y.Bus.GetAddress` answers the same address, and
 *             `org.a11y.Status.IsEnabled` is true.
 *   names     This process cannot take `org.a11y.atspi.Registry`, even
 *             asking to replace the owner: the name is the shim's.
 *   embed     `Socket.Embed` of a root makes it the desktop's child, and the
 *             reply names the registry's own desktop object.
 *
 * Usage: a11y-bus-probe RESULT_FILE DECOY_ADDRESS DECOY_BUS_ID
 *        a11y-bus-probe --bus-id ADDRESS   (the script's helper: print an id)
 * Exit 0 iff every check passed. The result file is what the script reads:
 * the shim's stdout is shared with its own log.
 */
#define _GNU_SOURCE

#include <errno.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include VITRIN_SD_BUS_H

extern char **environ;

static FILE *out;
static int failures;

static void report(bool ok, const char *check, const char *fmt, ...) {
	va_list ap;
	va_start(ap, fmt);
	fprintf(out, "%s %s: ", ok ? "ok" : "FAIL", check);
	vfprintf(out, fmt, ap);
	fputc('\n', out);
	fflush(out);
	va_end(ap);
	if (!ok) {
		failures++;
	}
}

static sd_bus *connect_to(const char *address) {
	sd_bus *bus = NULL;
	int r = sd_bus_new(&bus);
	if (r >= 0) {
		r = sd_bus_set_address(bus, address);
	}
	if (r >= 0) {
		r = sd_bus_set_bus_client(bus, 1);
	}
	if (r >= 0) {
		r = sd_bus_start(bus);
	}
	if (r < 0) {
		sd_bus_unref(bus);
		return NULL;
	}
	return bus;
}

/* org.freedesktop.DBus.GetId, malloc'd, or NULL. */
static char *bus_id(sd_bus *bus) {
	sd_bus_error err = SD_BUS_ERROR_NULL;
	sd_bus_message *reply = NULL;
	char *id = NULL;
	const char *s = NULL;
	if (sd_bus_call_method(bus, "org.freedesktop.DBus", "/org/freedesktop/DBus",
			"org.freedesktop.DBus", "GetId", &err, &reply, "") >= 0 &&
			sd_bus_message_read(reply, "s", &s) >= 0) {
		id = strdup(s);
	}
	sd_bus_message_unref(reply);
	sd_bus_error_free(&err);
	return id;
}

/* The pid owning `name`, or -1. */
static long owner_pid(sd_bus *bus, const char *name, char *owner, size_t cap) {
	sd_bus_error err = SD_BUS_ERROR_NULL;
	sd_bus_message *reply = NULL;
	const char *unique = NULL;
	uint32_t pid = 0;
	long result = -1;
	if (sd_bus_call_method(bus, "org.freedesktop.DBus", "/org/freedesktop/DBus",
			"org.freedesktop.DBus", "GetNameOwner", &err, &reply, "s", name) >= 0 &&
			sd_bus_message_read(reply, "s", &unique) >= 0) {
		snprintf(owner, cap, "%s", unique);
		sd_bus_message_unref(reply);
		reply = NULL;
		if (sd_bus_call_method(bus, "org.freedesktop.DBus", "/org/freedesktop/DBus",
				"org.freedesktop.DBus", "GetConnectionUnixProcessID", &err, &reply, "s",
				owner) >= 0 &&
				sd_bus_message_read(reply, "u", &pid) >= 0) {
			result = (long)pid;
		}
	}
	sd_bus_message_unref(reply);
	sd_bus_error_free(&err);
	return result;
}

int main(int argc, char **argv) {
	/* The script's helper mode: print a bus's id, so the decoy's id is known
	 * without this process ever being the app. */
	if (argc == 3 && strcmp(argv[1], "--bus-id") == 0) {
		sd_bus *bus = connect_to(argv[2]);
		char *id = bus != NULL ? bus_id(bus) : NULL;
		if (id == NULL) {
			fprintf(stderr, "cannot reach %s\n", argv[2]);
			return 1;
		}
		printf("%s\n", id);
		free(id);
		sd_bus_flush_close_unref(bus);
		return 0;
	}
	if (argc != 4) {
		fprintf(stderr, "usage: %s RESULT_FILE DECOY_ADDRESS DECOY_BUS_ID\n", argv[0]);
		return 2;
	}
	out = fopen(argv[1], "w");
	if (out == NULL) {
		perror(argv[1]);
		return 2;
	}
	const char *decoy_address = argv[2];
	const char *decoy_id = argv[3];

	/* --- env ---------------------------------------------------------------- */
	const char *atspi = getenv("AT_SPI_BUS_ADDRESS");
	const char *session = getenv("DBUS_SESSION_BUS_ADDRESS");
	report(atspi != NULL && atspi[0] != '\0', "env", "AT_SPI_BUS_ADDRESS=%s",
		atspi != NULL ? atspi : "(unset)");
	report(session != NULL && session[0] != '\0', "env", "DBUS_SESSION_BUS_ADDRESS=%s",
		session != NULL ? session : "(unset)");
	if (atspi == NULL || session == NULL) {
		fprintf(out, "RESULT failures=%d\n", failures + 1);
		return 1;
	}
	report(strcmp(atspi, session) == 0, "env",
		"both variables name one address (%s)", strcmp(atspi, session) == 0 ? "equal" : "DIFFER");
	int stray = 0;
	int decoy_seen = 0;
	for (char **e = environ; *e != NULL; e++) {
		if (strncmp(*e, "DBUS_", 5) == 0 && strncmp(*e, "DBUS_SESSION_BUS_ADDRESS=", 25) != 0) {
			report(false, "env", "a variable naming another bus survived: %s", *e);
			stray++;
		}
		if (strstr(*e, decoy_address) != NULL) {
			report(false, "env", "the decoy host bus's address reached the app: %s", *e);
			decoy_seen++;
		}
	}
	report(stray == 0, "env", "no other DBUS_* variable (%d found)", stray);
	report(decoy_seen == 0, "env", "the decoy host bus's address is in no variable (%d found)",
		decoy_seen);

	/* --- socket ------------------------------------------------------------- */
	const char *runtime = getenv("XDG_RUNTIME_DIR");
	char path[512] = "";
	const char *p = strstr(atspi, "unix:path=");
	if (p != NULL) {
		p += strlen("unix:path=");
		size_t n = strcspn(p, ",");
		if (n < sizeof(path)) {
			memcpy(path, p, n);
			path[n] = '\0';
		}
	}
	struct stat st;
	bool have = path[0] != '\0' && lstat(path, &st) == 0;
	report(have && S_ISSOCK(st.st_mode), "socket", "%s is a socket", path);
	report(have && (st.st_mode & 07777) == 0700, "socket", "mode %04o (want 0700)",
		have ? (unsigned)(st.st_mode & 07777) : 0u);
	report(have && st.st_uid == getuid(), "socket", "owner uid %u (want %u)",
		have ? (unsigned)st.st_uid : 0u, (unsigned)getuid());
	char want_path[512];
	snprintf(want_path, sizeof(want_path), "%s/a11y-bus", runtime != NULL ? runtime : "(unset)");
	report(strcmp(path, want_path) == 0, "socket", "in the shim's runtime dir (%s)", want_path);

	/* --- same-bus ----------------------------------------------------------- */
	sd_bus *by_atspi = connect_to(atspi);
	sd_bus *by_session = connect_to(session);
	char *id_atspi = by_atspi != NULL ? bus_id(by_atspi) : NULL;
	char *id_session = by_session != NULL ? bus_id(by_session) : NULL;
	report(id_atspi != NULL, "same-bus", "reached a bus by AT_SPI_BUS_ADDRESS (id %s)",
		id_atspi != NULL ? id_atspi : "-");
	report(id_session != NULL, "same-bus", "reached a bus by DBUS_SESSION_BUS_ADDRESS (id %s)",
		id_session != NULL ? id_session : "-");
	report(id_atspi != NULL && id_session != NULL && strcmp(id_atspi, id_session) == 0,
		"same-bus", "both variables reach the same bus");
	report(id_atspi != NULL && strcmp(id_atspi, decoy_id) != 0, "same-bus",
		"and it is not the decoy host bus (%s)", decoy_id);
	if (by_atspi == NULL) {
		fprintf(out, "RESULT failures=%d\n", failures);
		return 1;
	}

	/* --- registry ----------------------------------------------------------- */
	const char *names[] = { "org.a11y.atspi.Registry", "org.a11y.Bus" };
	for (size_t i = 0; i < 2; i++) {
		char owner[128] = "";
		long pid = owner_pid(by_atspi, names[i], owner, sizeof(owner));
		report(pid == (long)getppid(), "registry", "%s is owned by %s, pid %ld (the shim is %ld)",
			names[i], owner[0] != '\0' ? owner : "nobody", pid, (long)getppid());
	}

	/* --- status ------------------------------------------------------------- */
	{
		sd_bus_error err = SD_BUS_ERROR_NULL;
		sd_bus_message *reply = NULL;
		const char *addr = NULL;
		int r = sd_bus_call_method(by_atspi, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus",
			"GetAddress", &err, &reply, "");
		bool ok = r >= 0 && sd_bus_message_read(reply, "s", &addr) >= 0 && strcmp(addr, atspi) == 0;
		report(ok, "status", "org.a11y.Bus.GetAddress = %s", addr != NULL ? addr : "-");
		sd_bus_message_unref(reply);
		sd_bus_error_free(&err);
		int enabled = 0;
		r = sd_bus_get_property_trivial(by_atspi, "org.a11y.Bus", "/org/a11y/bus",
			"org.a11y.Status", "IsEnabled", &err, 'b', &enabled);
		report(r >= 0 && enabled, "status", "org.a11y.Status.IsEnabled = %s",
			r < 0 ? "(error)" : enabled ? "true" : "false");
		sd_bus_error_free(&err);
	}

	/* --- names -------------------------------------------------------------- */
	{
		int r = sd_bus_request_name(by_session, "org.a11y.atspi.Registry",
			SD_BUS_NAME_REPLACE_EXISTING);
		report(r == -EEXIST, "names",
			"taking org.a11y.atspi.Registry with REPLACE_EXISTING is refused (%s)",
			r >= 0 ? "GRANTED" : strerror(-r));
	}

	/* --- embed -------------------------------------------------------------- */
	{
		sd_bus_error err = SD_BUS_ERROR_NULL;
		sd_bus_message *reply = NULL;
		const char *desk_name = NULL, *desk_path = NULL, *me = NULL;
		sd_bus_get_unique_name(by_atspi, &me);
		int r = sd_bus_call_method(by_atspi, "org.a11y.atspi.Registry",
			"/org/a11y/atspi/accessible/root", "org.a11y.atspi.Socket", "Embed", &err, &reply,
			"(so)", me, "/org/a11y/atspi/accessible/root");
		bool ok = r >= 0 && sd_bus_message_read(reply, "(so)", &desk_name, &desk_path) >= 0 &&
			strcmp(desk_path, "/org/a11y/atspi/accessible/root") == 0;
		report(ok, "embed", "Embed answered the desktop %s %s", desk_name ? desk_name : "-",
			desk_path ? desk_path : "-");
		sd_bus_message_unref(reply);
		reply = NULL;
		sd_bus_error_free(&err);

		r = sd_bus_call_method(by_atspi, "org.a11y.atspi.Registry",
			"/org/a11y/atspi/accessible/root", "org.a11y.atspi.Accessible", "GetChildren", &err,
			&reply, "");
		bool found = false;
		if (r >= 0 && sd_bus_message_enter_container(reply, 'a', "(so)") >= 0) {
			const char *n = NULL, *o = NULL;
			while (sd_bus_message_read(reply, "(so)", &n, &o) > 0) {
				if (strcmp(n, me) == 0 && strcmp(o, "/org/a11y/atspi/accessible/root") == 0) {
					found = true;
				}
			}
		}
		report(found, "embed", "the embedded root is the desktop's child");
		sd_bus_message_unref(reply);
		sd_bus_error_free(&err);
	}

	fprintf(out, "RESULT failures=%d\n", failures);
	fclose(out);
	sd_bus_flush_close_unref(by_atspi);
	sd_bus_flush_close_unref(by_session);
	free(id_atspi);
	free(id_session);
	return failures == 0 ? 0 : 1;
}
