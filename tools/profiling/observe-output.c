// Print wl_output mode events for a snapshot or a live nested-session replay.
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <wayland-client.h>

static void geometry(void *data, struct wl_output *output, int32_t x, int32_t y,
                     int32_t width, int32_t height, int32_t subpixel,
                     const char *make, const char *model, int32_t transform) {}
static void mode(void *data, struct wl_output *output, uint32_t flags,
                 int32_t width, int32_t height, int32_t refresh) {
    printf("%u,%d,%d,%d,%u,%u\n", (uint32_t)(uintptr_t)data, width, height, refresh,
           !!(flags & WL_OUTPUT_MODE_CURRENT), !!(flags & WL_OUTPUT_MODE_PREFERRED));
    fflush(stdout);
}
// Bind version 1: only geometry and mode can be sent.
static const struct wl_output_listener output_listener = { .geometry = geometry, .mode = mode };

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t version) {
    if (strcmp(interface, wl_output_interface.name) != 0) return;
    struct wl_output *output = wl_registry_bind(registry, name, &wl_output_interface, 1);
    wl_output_add_listener(output, &output_listener, (void *)(uintptr_t)name);
}
static void removed(void *data, struct wl_registry *registry, uint32_t name) {}
static const struct wl_registry_listener globals = { .global = global, .global_remove = removed };

int main(int argc, char **argv) {
    if (argc > 2 || (argc == 2 && strcmp(argv[1], "--watch") != 0)) return 2;
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) { perror("wl_display_connect"); return 1; }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &globals, NULL);
    puts("global,width,height,refresh_mhz,current,preferred");
    int result = wl_display_roundtrip(display);
    if (result >= 0) result = wl_display_roundtrip(display);
    while (argc == 2 && result >= 0) result = wl_display_dispatch(display);
    wl_display_disconnect(display);
    return result < 0;
}
