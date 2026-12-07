// Interactive SHM client for measuring fullscreen placement and callbacks on named outputs.
// Each line is CONNECTOR RRGGBB [WIDTH HEIGHT ALPHA] (straight color and byte alpha). Print a receipt after a frame is presented.
#define _GNU_SOURCE
#include "xdg-shell.h"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>

struct monitor { struct wl_output *output; uint32_t id; int entered; char *name; struct monitor *next; };
static struct monitor *monitors;
static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm;
static int width, height, presented;
static unsigned int dmabuf_globals, sync_globals;
static int preferred_scale = 1;

static void enter(void *data, struct wl_surface *surface, struct wl_output *output) {
    for (struct monitor *m = monitors; m; m = m->next)
        if (m->output == output) m->entered = 1;
}
static void leave(void *data, struct wl_surface *surface, struct wl_output *output) {
    for (struct monitor *m = monitors; m; m = m->next)
        if (m->output == output) m->entered = 0;
}
#ifdef WL_SURFACE_PREFERRED_BUFFER_SCALE_SINCE_VERSION
static void buffer_scale(void *data, struct wl_surface *surface, int32_t factor) { preferred_scale = factor; }
static void transform(void *data, struct wl_surface *surface, uint32_t value) {}
#endif
static const struct wl_surface_listener surface_events = {
    .enter = enter, .leave = leave,
#ifdef WL_SURFACE_PREFERRED_BUFFER_SCALE_SINCE_VERSION
    .preferred_buffer_scale = buffer_scale, .preferred_buffer_transform = transform,
#endif
};
static void geometry(void *d, struct wl_output *o, int32_t x, int32_t y, int32_t w,
    int32_t h, int32_t subpixel, const char *make, const char *model, int32_t transform) {}
static void mode(void *d, struct wl_output *o, uint32_t flags, int32_t w, int32_t h, int32_t rate) {}
static void done(void *d, struct wl_output *o) {}
static void scale(void *d, struct wl_output *o, int32_t factor) {}
static void named(void *d, struct wl_output *o, const char *name) {
    struct monitor *m = d;
    free(m->name);
    m->name = strdup(name);
}
static void description(void *d, struct wl_output *o, const char *text) {}
static const struct wl_output_listener output_events = {geometry, mode, done, scale, named, description};
static void global(void *d, struct wl_registry *r, uint32_t id, const char *name, uint32_t version) {
    if (!strcmp(name, "wl_compositor"))
        compositor = wl_registry_bind(r, id, &wl_compositor_interface,
            version < (uint32_t)wl_compositor_interface.version ? version : (uint32_t)wl_compositor_interface.version);
    else if (!strcmp(name, "wl_shm"))
        shm = wl_registry_bind(r, id, &wl_shm_interface, 1);
    else if (!strcmp(name, "xdg_wm_base"))
        wm = wl_registry_bind(r, id, &xdg_wm_base_interface, 1);
    else if (!strcmp(name, "wl_output") && version >= 4) {
        struct monitor *m = calloc(1, sizeof *m);
        if (!m) exit(1);
        m->id = id;
        m->output = wl_registry_bind(r, id, &wl_output_interface, 4);
        wl_output_add_listener(m->output, &output_events, m);
        m->next = monitors;
        monitors = m;
    } else if (!strcmp(name, "zwp_linux_dmabuf_v1")) dmabuf_globals++;
    else if (!strcmp(name, "wp_linux_drm_syncobj_manager_v1")) sync_globals++;
}
static void removed(void *d, struct wl_registry *r, uint32_t id) {
    for (struct monitor **link = &monitors; *link; link = &(*link)->next) {
        struct monitor *m = *link;
        if (m->id != id) continue;
        *link = m->next;
        wl_output_release(m->output);
        free(m->name);
        free(m);
        return;
    }
}
static void ping(void *d, struct xdg_wm_base *base, uint32_t serial) { xdg_wm_base_pong(base, serial); }
static void configure(void *d, struct xdg_surface *xdg, uint32_t serial) { xdg_surface_ack_configure(xdg, serial); }
static void resize(void *d, struct xdg_toplevel *top, int32_t w, int32_t h, struct wl_array *states) {
    width = w; height = h;
}
static void close_window(void *d, struct xdg_toplevel *top) { exit(0); }
static void frame(void *d, struct wl_callback *callback, uint32_t ms) { presented = 1; wl_callback_destroy(callback); }
static const struct wl_callback_listener frame_listener = {frame};

static void release(void *d, struct wl_buffer *buffer) { wl_buffer_destroy(buffer); }
static const struct wl_buffer_listener buffer_listener = {release};

static int paint(struct wl_surface *surface, uint32_t rgb, int width, int height, int alpha) {
    uint32_t color = (uint32_t)alpha << 24;
    for (int shift = 0; shift < 24; shift += 8)
        color |= ((((rgb >> shift) & 255) * alpha + 127) / 255) << shift;
    if (width < 1 || height < 1 || (uint64_t)width * height > INT32_MAX / 4) return -1;
    int bytes = width * height * 4;
    int fd = memfd_create("strata-output-test", MFD_CLOEXEC);
    if (fd < 0) return -1;
    if (ftruncate(fd, bytes)) { close(fd); return -1; }
    uint32_t *pixels = mmap(NULL, bytes, PROT_WRITE, MAP_SHARED, fd, 0);
    if (pixels == MAP_FAILED) { close(fd); return -1; }
    for (int i = 0; i < bytes / 4; ++i) pixels[i] = color;
    munmap(pixels, bytes);
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, bytes);
    struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, width, height, width * 4,
        alpha == 255 ? WL_SHM_FORMAT_XRGB8888 : WL_SHM_FORMAT_ARGB8888);
    wl_buffer_add_listener(buffer, &buffer_listener, NULL);
    wl_shm_pool_destroy(pool);
    close(fd);
    presented = 0;
    wl_callback_add_listener(wl_surface_frame(surface), &frame_listener, NULL);
    wl_surface_attach(surface, buffer, 0, 0);
    wl_surface_damage_buffer(surface, 0, 0, width, height);
    wl_surface_commit(surface);
    return 0;
}
int main(void) {
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) return 1;
    struct wl_registry *r = wl_display_get_registry(display);
    wl_registry_add_listener(r, &(const struct wl_registry_listener){global, removed}, NULL);
    if (wl_display_roundtrip(display) < 0 || !wm || !shm || !compositor) return 1;
    xdg_wm_base_add_listener(wm, &(const struct xdg_wm_base_listener){ping}, NULL);
    struct wl_surface *s = wl_compositor_create_surface(compositor);
    wl_surface_add_listener(s, &surface_events, NULL);
    struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(wm, s);
    xdg_surface_add_listener(xdg, &(const struct xdg_surface_listener){configure}, NULL);
    struct xdg_toplevel *top = xdg_surface_get_toplevel(xdg);
    xdg_toplevel_add_listener(top, &(const struct xdg_toplevel_listener){.configure=resize, .close=close_window}, NULL);
    wl_surface_commit(s);
    if (wl_display_roundtrip(display) < 0 || dmabuf_globals > 1 || sync_globals > 1) return 1;
    printf("ready %u %u\n", dmabuf_globals, sync_globals);
    fflush(stdout);
    char name[128];
    unsigned int color;
    char line[256];
    while (fgets(line, sizeof line, stdin)) {
        if (!strcmp(line, "status\n")) {
            if (wl_display_roundtrip(display) < 0) return 1;
            printf("scale %d outputs", preferred_scale);
            for (struct monitor *m = monitors; m; m = m->next)
                if (m->entered && m->name) printf(" %s", m->name);
            puts("");
            fflush(stdout);
            continue;
        }
        int w = 0, h = 0, alpha = 255;
        char extra;
        int fields = sscanf(line, "%127s %6x %d %d %d %c", name, &color, &w, &h, &alpha, &extra);
        if (!(fields == 2 || (fields == 5 && w > 0 && h > 0 && alpha >= 0 && alpha <= 255))) return 1;
        struct monitor *m = monitors;
        while (m && (!m->name || strcmp(m->name, name))) m = m->next;
        if (!m) return 1;
        xdg_toplevel_set_fullscreen(top, m->output);
        if (wl_display_roundtrip(display) < 0 || paint(s, color, w ? w : width, h ? h : height, alpha) < 0) return 1;
        while (!presented) if (wl_display_dispatch(display) < 0) return 1;
        printf("%s %06x %d %d\n", name, color, width, height);
        fflush(stdout);
    }
    wl_display_disconnect(display);
    return 0;
}
