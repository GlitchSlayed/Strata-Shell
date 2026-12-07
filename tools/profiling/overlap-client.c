// Wayland SHM fixture for fractional opacity and damage in window previews.
// Each newline updates a rotating set of lower subsurfaces in one parent commit.
#define _GNU_SOURCE
#include "xdg-shell.h"
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>

static struct wl_compositor *compositor;
static struct wl_subcompositor *subcompositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm;
static int configured, delivered;

static void ping(void *data, struct xdg_wm_base *base, uint32_t serial) {
    xdg_wm_base_pong(base, serial);
}
static const struct xdg_wm_base_listener wm_listener = { .ping = ping };

static void global(void *data, struct wl_registry *registry, uint32_t id,
                   const char *name, uint32_t version) {
    if (!strcmp(name, "wl_compositor") && version >= 4)
        compositor = wl_registry_bind(registry, id, &wl_compositor_interface, 4);
    else if (!strcmp(name, "wl_subcompositor"))
        subcompositor = wl_registry_bind(registry, id, &wl_subcompositor_interface, 1);
    else if (!strcmp(name, "wl_shm"))
        shm = wl_registry_bind(registry, id, &wl_shm_interface, 1);
    else if (!strcmp(name, "xdg_wm_base")) {
        wm = wl_registry_bind(registry, id, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(wm, &wm_listener, NULL);
    }
}
static void removed(void *data, struct wl_registry *registry, uint32_t id) {}
static const struct wl_registry_listener registry_listener = { global, removed };
static void configure(void *data, struct xdg_surface *xdg, uint32_t serial) {
    xdg_surface_ack_configure(xdg, serial);
    configured = 1;
}
static const struct xdg_surface_listener xdg_listener = { .configure = configure };
static void resize(void *data, struct xdg_toplevel *top, int32_t w, int32_t h, struct wl_array *states) {}
static void close_window(void *data, struct xdg_toplevel *top) { exit(0); }
static const struct xdg_toplevel_listener top_listener = { .configure = resize, .close = close_window };

static void release(void *data, struct wl_buffer *buffer) { wl_buffer_destroy(buffer); }
static const struct wl_buffer_listener buffer_listener = { .release = release };
static void frame_done(void *data, struct wl_callback *callback, uint32_t time) {
    delivered++;
    wl_callback_destroy(callback);
}
static const struct wl_callback_listener frame_listener = { .done = frame_done };

// A positive border selects an ARGB surface with an opaque center and translucent edges.
static void paint(struct wl_surface *surface, int w, int h, int border, uint32_t color) {
    size_t bytes = (size_t)w * h * 4;
    int fd = memfd_create("strata-overlap-client", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, bytes)) { perror("frame allocation"); exit(2); }
    uint32_t *pixels = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (pixels == MAP_FAILED) { perror("mmap"); exit(2); }
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++)
            pixels[y * w + x] = x < border || x >= w - border || y < border || y >= h - border
                ? 0x400b2b18 : color;
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, bytes);
    struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, w, h, w * 4,
        border ? WL_SHM_FORMAT_ARGB8888 : WL_SHM_FORMAT_XRGB8888);
    wl_buffer_add_listener(buffer, &buffer_listener, NULL);
    wl_surface_attach(surface, buffer, 0, 0);
    wl_surface_damage_buffer(surface, 0, 0, w, h);
    wl_surface_commit(surface);
    wl_shm_pool_destroy(pool);
    munmap(pixels, bytes);
    close(fd);
}

static int number(const char *arg, int min, int max) {
    char *end;
    errno = 0;
    long value = strtol(arg, &end, 10);
    if (errno || end == arg || *end || value < min || value > max) {
        fprintf(stderr, "expected an integer from %d to %d, got %s\n", min, max, arg);
        exit(2);
    }
    return (int)value;
}

enum { columns = 9, rows = 8, cells = columns * rows };

int main(int argc, char **argv) {
    int width = 415, hint = 0, inset = 0, callback_only = 0, cycle = 0;
    int damage_cells = cells, repaint_all = 0, child_callbacks = 0, stage_children = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--opaque")) hint = 1;
        else if (!strcmp(argv[i], "--wait-frame")) continue;  /* Every paint waits for its callback. */
        else if (!strcmp(argv[i], "--cycle-coverage")) cycle = 1;
        else if (!strcmp(argv[i], "--stage-children")) stage_children = 1;
        else if (!strcmp(argv[i], "--child-callbacks")) child_callbacks = 1;
        else if (!strcmp(argv[i], "--callback-only")) callback_only = 1;
        else if (!strcmp(argv[i], "--repaint-all")) repaint_all = 1;
        else if (!strcmp(argv[i], "--damage-cells") && i + 1 < argc)
            damage_cells = number(argv[++i], 1, cells);
        else if (!strcmp(argv[i], "--width") && i + 1 < argc) width = number(argv[++i], 320, 2048);
        else if (!strcmp(argv[i], "--inset") && i + 1 < argc) inset = number(argv[++i], 0, 2);
        else {
            fprintf(stderr, "usage: %s [--width 320..2048] [--opaque] [--inset 0..2] [--wait-frame] [--damage-cells 1..72] [--repaint-all] [--child-callbacks] [--stage-children] [--callback-only | --cycle-coverage]\n", argv[0]);
            return 2;
        }
    }
    if ((callback_only && cycle) || ((callback_only || cycle) && (damage_cells != cells || repaint_all))) return 2;
    if (stage_children && !child_callbacks) return 2;
    int report_callbacks = getenv("STRATA_PROFILE_ROUND_COUNTS") != NULL;
    int height = width * 9 / 16;
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) { perror("wl_display_connect"); return 1; }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    if (wl_display_roundtrip(display) < 0 || !compositor || !subcompositor || !shm || !wm) return 1;
    struct wl_surface *parent = wl_compositor_create_surface(compositor);
    struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(wm, parent);
    xdg_surface_add_listener(xdg, &xdg_listener, NULL);
    struct xdg_toplevel *top = xdg_surface_get_toplevel(xdg);
    xdg_toplevel_add_listener(top, &top_listener, NULL);
    xdg_toplevel_set_title(top, "Subsurface opacity");
    wl_surface_commit(parent);
    while (!configured) if (wl_display_dispatch(display) < 0) return 1;

    struct { struct wl_surface *surface; int w, h, alternate; } backing[cells] = {0};
    struct { struct wl_surface *surface; struct wl_subsurface *role; int x, y, w, h, edge; } cover[cells];
    for (int i = 0; i < cells; i++) {
        int x = (i % columns) * (width / columns) + 1, y = (i / columns) * (height / rows) + 1;
        int w = width / columns - 3 - i % 5, h = height / rows - 3 - i % 3;
        int edge = 1 + i % 6, offset = i % 3 - 1;
        struct wl_surface *front = wl_compositor_create_surface(compositor);
        struct wl_subsurface *above = wl_subcompositor_get_subsurface(subcompositor, front, parent);
        cover[i].surface = front;
        cover[i].role = above;
        cover[i].x = x; cover[i].y = y;
        cover[i].w = w; cover[i].h = h; cover[i].edge = edge;
        wl_subsurface_set_position(above, x, y);
        backing[i].surface = wl_compositor_create_surface(compositor);
        backing[i].w = w - 2 * (edge + inset);
        backing[i].h = h - 2 * (edge + inset);
        struct wl_subsurface *below = wl_subcompositor_get_subsurface(subcompositor, backing[i].surface, parent);
        wl_subsurface_set_position(below, x + edge + offset + inset, y + edge + inset);
        wl_subsurface_place_above(above, backing[i].surface);
        if (hint) {
            struct wl_region *region = wl_compositor_create_region(compositor);
            wl_region_add(region, edge, edge, w - 2 * edge, h - 2 * edge);
            wl_surface_set_opaque_region(front, region);
            wl_region_destroy(region);
        }
        paint(front, w, h, edge, 0xff2eae62);
    }
    for (unsigned step = 0;; step++) {
        delivered = 0;
        int expected_callbacks = child_callbacks ? cells : 1;
        for (int i = 0; i < expected_callbacks; i++) {
            struct wl_surface *target = child_callbacks ? backing[i].surface : parent;
            wl_callback_add_listener(wl_surface_frame(target), &frame_listener, NULL);
            if (child_callbacks) wl_surface_commit(target);
        }
        if (cycle && step) {
            for (int i = 0; i < cells; i++) {
                struct wl_surface *front = cover[i].surface;
                switch (step % 8) {
                case 1:
                    // Change just the opacity hint. Both hints describe real opaque pixels.
                    if (hint) {
                        struct wl_region *region = wl_compositor_create_region(compositor);
                        wl_region_add(region, cover[i].edge, cover[i].edge,
                            (cover[i].w - 2 * cover[i].edge) / 2, cover[i].h - 2 * cover[i].edge);
                        wl_surface_set_opaque_region(front, region);
                        wl_region_destroy(region);
                        wl_surface_commit(front);
                    }
                    break;
                case 2: wl_subsurface_set_position(cover[i].role, cover[i].x - 7, cover[i].y + 3); break;
                case 3: wl_subsurface_place_below(cover[i].role, backing[i].surface); break;
                case 4:
                    if (i % 2 == 0) {
                        wl_surface_attach(front, NULL, 0, 0);
                        wl_surface_commit(front);
                    }
                    break;
                case 5:
                    if (i % 2 == 0) paint(front, cover[i].w, cover[i].h, cover[i].edge, 0xff2eae62);
                    break;
                case 6:
                    wl_subsurface_set_position(cover[i].role, cover[i].x, cover[i].y);
                    wl_subsurface_place_above(cover[i].role, backing[i].surface);
                    if (hint) {
                        struct wl_region *region = wl_compositor_create_region(compositor);
                        wl_region_add(region, cover[i].edge, cover[i].edge,
                            cover[i].w - 2 * cover[i].edge, cover[i].h - 2 * cover[i].edge);
                        wl_surface_set_opaque_region(front, region);
                        wl_region_destroy(region);
                        wl_surface_commit(front);
                    }
                    break;
                }
            }
        }
        // Keep the first seven coverage updates on the same client pixels.
        if (!step || (!callback_only && (!cycle || step % 8 == 0))) {
            int changed[cells] = {0};
            for (int j = 0; step && j < damage_cells; j++) {
                unsigned i = ((step - 1) % cells + j * cells / damage_cells) % cells;
                changed[i] = 1;
                backing[i].alternate ^= 1;
            }
            for (int i = 0; i < cells; i++) {
                if (!step || changed[i] || repaint_all)
                    paint(backing[i].surface, backing[i].w, backing[i].h, 0,
                          backing[i].alternate ? 0xffe84e12 : 0xffd211a0);
            }
        }
        if (!step) paint(parent, width, height, 0, 0xff182bb9);
        else {
            if (stage_children) {
                // The compositor has received the child requests, but the parent has not applied them.
                if (wl_display_roundtrip(display) < 0 || delivered) return 1;
                printf("staged %u\n", step);
                fflush(stdout);
                if (getchar() != '\n') break;
                // Dispatch any replies that arrived while the driver held the transaction.
                if (wl_display_roundtrip(display) < 0 || delivered) return 1;
            }
            wl_surface_commit(parent);
        }
        while (delivered < expected_callbacks) if (wl_display_dispatch(display) < 0) return 1;
        printf("paint %u %d %d", step, width, height);
        if (report_callbacks) printf(" callbacks=%d", delivered);
        putchar('\n');
        fflush(stdout);
        if (getchar() != '\n') break;
    }
    wl_display_disconnect(display);
    return 0;
}
