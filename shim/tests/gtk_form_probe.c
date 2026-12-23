/* gtk_form_probe.c -- the node-scoped text gate's app: three real GTK 3 text
 * entries, one above the other, that report what landed in each.
 *
 * SPDX-License-Identifier: MPL-2.0
 *
 * A `node:` grant over one entry must not reach the next one. Whether a Tab
 * leaves an entry is the toolkit's behaviour and not the shim's, so the gate
 * (tests/integration/test_real_node_text.py) needs a real toolkit with more
 * than one field. An ordinary GTK app with an ordinary accessibility bridge.
 *
 *   FORM nick=<text> card=<text> iban=<text>   after every change
 *   ACTIVATE <entry's name>                    Return in an entry
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <gtk/gtk.h>

static const char *const names[3] = {"Nickname", "Card number", "IBAN"};
static GtkWidget *entries[3];

static void on_changed(GtkWidget *w, gpointer data) {
	(void)w;
	(void)data;
	printf("FORM nick=%s card=%s iban=%s\n",
		gtk_entry_get_text(GTK_ENTRY(entries[0])),
		gtk_entry_get_text(GTK_ENTRY(entries[1])),
		gtk_entry_get_text(GTK_ENTRY(entries[2])));
	fflush(stdout);
}

static void on_activate(GtkWidget *w, gpointer data) {
	(void)w;
	printf("ACTIVATE %s\n", (const char *)data);
	fflush(stdout);
}

static gboolean on_timeout(gpointer data) {
	(void)data;
	gtk_main_quit();
	return G_SOURCE_REMOVE;
}

int main(int argc, char **argv) {
	int run_ms = 60000;
	for (int i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--run-ms") == 0 && i + 1 < argc) {
			run_ms = atoi(argv[++i]);
		}
	}

	gtk_init(&argc, &argv);
	GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
	GtkWidget *box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 8);
	for (int i = 0; i < 3; i++) {
		entries[i] = gtk_entry_new();
		atk_object_set_name(gtk_widget_get_accessible(entries[i]), names[i]);
		gtk_container_add(GTK_CONTAINER(box), entries[i]);
	}
	for (int i = 0; i < 3; i++) {
		g_signal_connect(entries[i], "changed", G_CALLBACK(on_changed), NULL);
		g_signal_connect(entries[i], "activate", G_CALLBACK(on_activate),
			(gpointer)names[i]);
	}
	gtk_container_add(GTK_CONTAINER(window), box);
	gtk_window_set_default_size(GTK_WINDOW(window), 480, 200);
	gtk_widget_show_all(window);
	gtk_widget_grab_focus(entries[0]);

	g_timeout_add((guint)run_ms, on_timeout, NULL);
	gtk_main();
	return 0;
}
