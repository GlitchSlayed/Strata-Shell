// Measure the protocol cost of live wl_surfaces without buffers or a fractional-scale binding.
// Start the client, then send one newline to allocate and another to release all surfaces.
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>

struct probe {
    struct wl_compositor *compositor;
    unsigned version;
    unsigned scale_events;
    int last_scale;
};

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t offered) {
    struct probe *probe = data;
    if (strcmp(interface, wl_compositor_interface.name) == 0 && offered >= probe->version)
        probe->compositor = wl_registry_bind(registry, name, &wl_compositor_interface, probe->version);
}

static void removed(void *data, struct wl_registry *registry, uint32_t name) {}
static const struct wl_registry_listener registry_events = { .global = global, .global_remove = removed };

static void scale(void *data, struct wl_surface *surface, int32_t factor) {
    struct probe *probe = data;
    probe->scale_events++;
    probe->last_scale = factor;
}

static void transform(void *data, struct wl_surface *surface, uint32_t transform) {}

static const struct wl_surface_listener surface_events = {
    .preferred_buffer_scale = scale,
    .preferred_buffer_transform = transform,
};

int main(int argc, char **argv) {
    if (argc != 3 || (strcmp(argv[1], "5") != 0 && strcmp(argv[1], "6") != 0)) {
        fprintf(stderr, "Usage: %s VERSION(5|6) SURFACE_COUNT\n", argv[0]);
        return 2;
    }
    char *end;
    errno = 0;
    long count = strtol(argv[2], &end, 10);
    if (errno || *end || count < 1 || count > 100000)
        return 2;

    struct probe probe = { .version = (unsigned)(argv[1][0] - '0'), .last_scale = 1 };
    struct wl_display *display = wl_display_connect(NULL);
    if (!display)
        return 1;
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_events, &probe);
    if (wl_display_roundtrip(display) < 0 || !probe.compositor) {
        fprintf(stderr, "Unable to bind wl_compositor version %u\n", probe.version);
        return 1;
    }
    struct wl_surface **surfaces = calloc((size_t)count, sizeof(*surfaces));
    if (!surfaces)
        return 1;
    puts("ready");
    fflush(stdout);
    if (getchar() != '\n')
        return 1;

    for (long i = 0; i < count; i++) {
        surfaces[i] = wl_compositor_create_surface(probe.compositor);
        if (!surfaces[i] || wl_surface_add_listener(surfaces[i], &surface_events, &probe) < 0)
            return 1;
        if ((i + 1) % 256 == 0 && wl_display_roundtrip(display) < 0)
            return 1;
    }
    if (wl_display_roundtrip(display) < 0)
        return 1;
    printf("allocated %ld %u %d\n", count, probe.scale_events, probe.last_scale);
    fflush(stdout);
    if (getchar() != '\n')
        return 1;

    for (long i = 0; i < count; i++) {
        wl_surface_destroy(surfaces[i]);
        if ((i + 1) % 256 == 0 && wl_display_roundtrip(display) < 0)
            return 1;
    }
    if (wl_display_roundtrip(display) < 0)
        return 1;
    puts("released");
    fflush(stdout);
    free(surfaces);
    wl_compositor_destroy(probe.compositor);
    wl_registry_destroy(registry);
    wl_display_disconnect(display);
    return 0;
}
