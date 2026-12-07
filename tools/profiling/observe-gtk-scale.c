// Show how an ordinary GTK4 Wayland client sees live compositor scaling.
// Records changes to the mapped surface only. Requires GTK 4.12 or later.
#include <gtk/gtk.h>
#include <stdio.h>
#include <string.h>

static void report(GdkSurface *surface) {
    static int last_width, last_height, last_integer;
    static double last_scale;
    int width = gdk_surface_get_width(surface), height = gdk_surface_get_height(surface);
    int integer = gdk_surface_get_scale_factor(surface);
    double scale = gdk_surface_get_scale(surface);
    if (width == last_width && height == last_height && scale == last_scale && integer == last_integer)
        return;
    last_width = width;
    last_height = height;
    last_scale = scale;
    last_integer = integer;
    printf("%d,%d,%.9f,%d\n", width, height, scale, integer);
    fflush(stdout);
}

static void layout(GdkSurface *surface, int width, int height, gpointer data) {
    report(surface);
}

static void changed(GdkSurface *surface, GParamSpec *property, gpointer data) {
    report(surface);
}

static void mapped(GtkWidget *window, gpointer data) {
    GdkSurface *surface = gtk_native_get_surface(GTK_NATIVE(window));
    g_signal_connect(surface, "layout", G_CALLBACK(layout), NULL);
    g_signal_connect(surface, "notify::scale", G_CALLBACK(changed), NULL);
    report(surface);
}

static void draw(GtkDrawingArea *area, cairo_t *cr, int width, int height, gpointer data) {
    cairo_set_source_rgb(cr, .125, .25, .5);
    cairo_paint(cr);
    cairo_set_source_rgb(cr, .75, .5, .25);
    cairo_rectangle(cr, 32, 32, 96, 72);
    cairo_fill(cr);
}

static gboolean close_window(GtkWindow *window, GMainLoop *loop) {
    g_main_loop_quit(loop);
    return FALSE;
}

int main(int argc, char **argv) {
    if (argc > 2) { fprintf(stderr, "Usage: %s [CONNECTOR]\n", argv[0]); return 2; }
    gtk_init();
    GMainLoop *loop = g_main_loop_new(NULL, FALSE);
    GtkWidget *window = gtk_window_new();
    GtkWidget *area = gtk_drawing_area_new();
    gtk_window_set_title(GTK_WINDOW(window), "Strata display scale probe");
    gtk_window_set_decorated(GTK_WINDOW(window), FALSE);
    gtk_drawing_area_set_draw_func(GTK_DRAWING_AREA(area), draw, NULL, NULL);
    gtk_window_set_child(GTK_WINDOW(window), area);
    g_signal_connect(window, "map", G_CALLBACK(mapped), NULL);
    g_signal_connect(window, "close-request", G_CALLBACK(close_window), loop);
    puts("logical_width,logical_height,surface_scale,integer_scale");
    if (argc == 2) {
        GListModel *outputs = gdk_display_get_monitors(gtk_widget_get_display(window));
        gboolean found = FALSE;
        for (guint i = 0; i < g_list_model_get_n_items(outputs); i++) {
            GdkMonitor *output = g_list_model_get_item(outputs, i);
            found = g_strcmp0(gdk_monitor_get_connector(output), argv[1]) == 0;
            if (found) gtk_window_fullscreen_on_monitor(GTK_WINDOW(window), output);
            g_object_unref(output);
            if (found) break;
        }
        if (!found) { fprintf(stderr, "Unknown connector: %s\n", argv[1]); return 2; }
    } else {
        gtk_window_maximize(GTK_WINDOW(window));
    }
    gtk_window_present(GTK_WINDOW(window));
    g_main_loop_run(loop);
    g_main_loop_unref(loop);
    return 0;
}
