// SPDX-License-Identifier: MPL-2.0
/*
 * a11y_fixture.c -- a GTK 3 app that mutates its own accessible tree on
 * command (P2.1.4, issue #326).
 *
 * A COMPONENT-TEST INSTRUMENT, NEVER GATE EVIDENCE. The plan's §4 seam table
 * says so in as many words: a repo-authored fixture is a component test,
 * because the whole claim of E2.1 is that UNMODIFIED apps expose structure,
 * and that claim's gate is ★P2.1.9. What this fixture is for is narrower:
 * the convergence test (tests/a11y_converge.py) needs a tree it can change
 * on purpose, one mutation at a time, and then check the shim's mirror
 * against a fresh walk of the same bus.
 *
 * It is an ordinary GTK 3 app with an ordinary atk-bridge: nothing here
 * talks AT-SPI. Every mutation is a GTK call, and the signals the collector
 * sees are the ones the real bridge sends for it.
 *
 *   window
 *     outer box
 *       entry           insert / delete        -> object:text-changed
 *       inner box       add-check / add-label  -> object:children-changed
 *         children      remove                 -> object:children-changed
 *                       toggle / sensitive     -> object:state-changed
 *                       name / desc            -> object:property-change
 *
 * Commands arrive one per line on the FIFO given as --commands; after
 * applying each one the fixture appends "ack <n>" to the --acks file, so
 * the driver knows the app has done it before it walks. Child indices are
 * positions in the inner box.
 *
 *   add-check TEXT | add-label TEXT | remove I | toggle I | sensitive I
 *   name I TEXT | desc I TEXT | insert POS TEXT | delete START END
 *   burst N   (N entry inserts and N entry name changes, in one go)
 *   pack-check TEXT  (a check button the bridge never announces: below)
 *   add-many N  (N labels in one go: one child list grows by N at once)
 *   quit
 */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <gtk/gtk.h>

static GtkWidget *inner;
static GtkWidget *entry;
static FILE *acks;
static unsigned long seq;

static GtkWidget *nth_child(int i) {
	GList *kids = gtk_container_get_children(GTK_CONTAINER(inner));
	GtkWidget *w = i >= 0 ? g_list_nth_data(kids, (guint)i) : NULL;
	g_list_free(kids);
	return w;
}

/* ATK does not notify an object's FIRST name or description
 * (atk_object_set_name/_description: "Do not notify for initial ...
 * setting", GNOME bug 665870), so the bridge sends no property-change for
 * it and no mirror built from signals can learn of it. Every widget the
 * fixture names is therefore primed with both before it is shown: what the
 * convergence test measures is the collector applying the signals the
 * bridge DOES send. The silent first set is a property of real GTK apps
 * too, and a11y.h publishes it as one. */
static void prime(GtkWidget *w, const char *name) {
	AtkObject *acc = gtk_widget_get_accessible(w);
	atk_object_set_name(acc, name);
	atk_object_set_description(acc, "initial");
}

/* gtk_container_add, never gtk_box_pack_start: GtkContainerAccessible
 * turns the container's "add" signal into children-changed:add, and
 * gtk_box_pack_start parents the child without emitting it, so a child
 * packed that way is not announced. Also a property of real GTK 3 apps,
 * published in a11y.h, and used on purpose by pack_child below. */
static void add_child(GtkWidget *w, const char *name) {
	prime(w, name);
	gtk_container_add(GTK_CONTAINER(inner), w);
	gtk_widget_show(w);
}

/* gtk_box_pack_start, on purpose: the child is parented with no
 * children-changed (add_child says why), so the collector learns of it only
 * from the signals it sends itself once shown -- the climb in a11y.c. */
static void pack_child(GtkWidget *w, const char *name) {
	prime(w, name);
	gtk_box_pack_start(GTK_BOX(inner), w, FALSE, FALSE, 0);
	gtk_widget_show(w);
}

/* Returns FALSE for a command it does not understand or cannot apply; the
 * driver treats a missing ack as a failure, so nothing here is silent. */
static gboolean apply(char *line) {
	char *arg = strchr(line, ' ');
	if (arg != NULL) {
		*arg++ = '\0';
	}
	const char *cmd = line;
	if (strcmp(cmd, "quit") == 0) {
		gtk_main_quit();
		return TRUE;
	}
	if (arg == NULL) {
		return FALSE;
	}
	if (strcmp(cmd, "add-check") == 0) {
		add_child(gtk_check_button_new_with_label(arg), arg);
		return TRUE;
	}
	if (strcmp(cmd, "add-label") == 0) {
		add_child(gtk_label_new(arg), arg);
		return TRUE;
	}
	if (strcmp(cmd, "pack-check") == 0) {
		pack_child(gtk_check_button_new_with_label(arg), arg);
		return TRUE;
	}
	if (strcmp(cmd, "add-many") == 0) {
		int n = atoi(arg);
		if (n <= 0) {
			return FALSE;
		}
		for (int k = 0; k < n; k++) {
			char name[32];
			snprintf(name, sizeof(name), "many-%lu-%d", seq, k);
			add_child(gtk_label_new(name), name);
		}
		return TRUE;
	}
	if (strcmp(cmd, "insert") == 0 || strcmp(cmd, "name") == 0 || strcmp(cmd, "desc") == 0) {
		char *text = strchr(arg, ' ');
		if (text == NULL) {
			return FALSE;
		}
		*text++ = '\0';
		int n = atoi(arg);
		if (strcmp(cmd, "insert") == 0) {
			gint pos = n;
			gtk_editable_insert_text(GTK_EDITABLE(entry), text, -1, &pos);
			return TRUE;
		}
		GtkWidget *w = nth_child(n);
		if (w == NULL) {
			return FALSE;
		}
		AtkObject *acc = gtk_widget_get_accessible(w);
		if (strcmp(cmd, "name") == 0) {
			atk_object_set_name(acc, text);
		} else {
			atk_object_set_description(acc, text);
		}
		return TRUE;
	}
	if (strcmp(cmd, "delete") == 0) {
		int start = 0, end = 0;
		if (sscanf(arg, "%d %d", &start, &end) != 2) {
			return FALSE;
		}
		gtk_editable_delete_text(GTK_EDITABLE(entry), start, end);
		return TRUE;
	}
	if (strcmp(cmd, "burst") == 0) {
		int n = atoi(arg);
		AtkObject *acc = gtk_widget_get_accessible(entry);
		for (int k = 0; k < n; k++) {
			/* An explicit offset: GTK reports an insert at -1 ("append")
			 * as offset -1, which the collector re-reads rather than guess
			 * at; the driver sends some of those on purpose, and the burst
			 * measures payload application instead. */
			gint pos = (gint)gtk_entry_get_text_length(GTK_ENTRY(entry));
			gtk_editable_insert_text(GTK_EDITABLE(entry), "b", -1, &pos);
			char name[32];
			snprintf(name, sizeof(name), "burst-%lu-%d", seq, k);
			atk_object_set_name(acc, name);
		}
		return TRUE;
	}
	GtkWidget *w = nth_child(atoi(arg));
	if (w == NULL) {
		return FALSE;
	}
	if (strcmp(cmd, "remove") == 0) {
		gtk_widget_destroy(w);
		return TRUE;
	}
	if (strcmp(cmd, "toggle") == 0) {
		if (!GTK_IS_TOGGLE_BUTTON(w)) {
			return FALSE;
		}
		GtkToggleButton *t = GTK_TOGGLE_BUTTON(w);
		gtk_toggle_button_set_active(t, !gtk_toggle_button_get_active(t));
		return TRUE;
	}
	if (strcmp(cmd, "sensitive") == 0) {
		gtk_widget_set_sensitive(w, !gtk_widget_get_sensitive(w));
		return TRUE;
	}
	return FALSE;
}

static gboolean on_commands(GIOChannel *ch, GIOCondition cond, gpointer data) {
	(void)cond;
	(void)data;
	for (;;) {
		gchar *line = NULL;
		gsize len = 0, term = 0;
		GIOStatus st = g_io_channel_read_line(ch, &line, &len, &term, NULL);
		if (st != G_IO_STATUS_NORMAL || line == NULL) {
			g_free(line);
			return st != G_IO_STATUS_ERROR && st != G_IO_STATUS_EOF;
		}
		line[term] = '\0';
		seq++;
		gboolean ok = apply(line);
		fprintf(acks, "%s %lu\n", ok ? "ack" : "nak", seq);
		fflush(acks);
		g_free(line);
	}
}

int main(int argc, char **argv) {
	const char *commands = NULL, *acks_path = NULL;
	for (int i = 1; i + 1 < argc; i += 2) {
		if (strcmp(argv[i], "--commands") == 0) {
			commands = argv[i + 1];
		} else if (strcmp(argv[i], "--acks") == 0) {
			acks_path = argv[i + 1];
		}
	}
	if (commands == NULL || acks_path == NULL) {
		fprintf(stderr, "usage: %s --commands FIFO --acks FILE\n", argv[0]);
		return 2;
	}
	gtk_init(&argc, &argv);

	/* O_RDWR on the FIFO: this process is then always one of its writers,
	 * so the driver closing its end is never an EOF that ends the app. */
	int fd = open(commands, O_RDWR | O_NONBLOCK | O_CLOEXEC);
	if (fd < 0) {
		fprintf(stderr, "a11y-fixture: %s: %s\n", commands, strerror(errno));
		return 1;
	}
	acks = fopen(acks_path, "a");
	if (acks == NULL) {
		fprintf(stderr, "a11y-fixture: %s: %s\n", acks_path, strerror(errno));
		return 1;
	}

	GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
	gtk_window_set_title(GTK_WINDOW(window), "vitrin a11y fixture");
	gtk_window_set_default_size(GTK_WINDOW(window), 400, 300);
	g_signal_connect(window, "destroy", G_CALLBACK(gtk_main_quit), NULL);
	GtkWidget *outer = gtk_box_new(GTK_ORIENTATION_VERTICAL, 4);
	entry = gtk_entry_new();
	inner = gtk_box_new(GTK_ORIENTATION_VERTICAL, 2);
	gtk_box_pack_start(GTK_BOX(outer), entry, FALSE, FALSE, 0);
	gtk_box_pack_start(GTK_BOX(outer), inner, TRUE, TRUE, 0);
	gtk_container_add(GTK_CONTAINER(window), outer);
	prime(entry, "entry");
	add_child(gtk_check_button_new_with_label("alpha"), "alpha");
	add_child(gtk_label_new("beta"), "beta");
	add_child(gtk_check_button_new_with_label("gamma"), "gamma");
	gtk_widget_show_all(window);

	GIOChannel *ch = g_io_channel_unix_new(fd);
	g_io_channel_set_flags(ch, G_IO_FLAG_NONBLOCK, NULL);
	g_io_add_watch(ch, G_IO_IN, on_commands, NULL);

	gtk_main();
	fclose(acks);
	return 0;
}
