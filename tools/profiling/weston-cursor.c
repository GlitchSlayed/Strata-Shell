// Only for a private, headless Weston 15 test with --fake-seat. This module
// drives a single test motion and samples that seat's cursor surface, never
// the desktop. Requiring a private working directory also isolates the FIFO.
#include <libweston/libweston.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

extern void notify_motion_absolute(struct weston_seat *, const struct timespec *,
                                   struct weston_coord_global);
extern void notify_pointer_frame(struct weston_seat *);

// Snapshot only fixture-sized cursor buffers while the host still owns them.
// GL backends can drop the SHM attachment immediately after their upload.
struct sample {
    struct weston_surface *surface;
    struct wl_listener commit, destroy;
    int w, h, equal;
    uint32_t first;
};

static void committed(struct wl_listener *listener, void *data) {
    (void)data;
    struct sample *s = wl_container_of(listener, s, commit);
    struct weston_buffer_reference ref = s->surface->buffer_ref;
    s->equal = 0;
    if (!ref.buffer || ref.type != BUFFER_MAY_BE_ACCESSED ||
        ref.buffer->type != WESTON_BUFFER_SHM || !ref.buffer->shm_buffer)
        return;
    struct wl_shm_buffer *buffer = ref.buffer->shm_buffer;
    int w = wl_shm_buffer_get_width(buffer), h = wl_shm_buffer_get_height(buffer);
    if (w < 32 || w > 64 || w % 8 || h != 3 * w / 4 ||
        wl_shm_buffer_get_stride(buffer) != w * 4 ||
        wl_shm_buffer_get_format(buffer) != WL_SHM_FORMAT_ARGB8888)
        return;
    s->w = w;
    s->h = h;
    wl_shm_buffer_begin_access(buffer);
    const unsigned char *pixels = wl_shm_buffer_get_data(buffer);
    memcpy(&s->first, pixels, 4);
    for (int i = 0; i < w * h; i++)
        s->equal += memcmp(pixels + 4 * i, &s->first, 4) == 0;
    wl_shm_buffer_end_access(buffer);
}

static void destroyed(struct wl_listener *listener, void *data) {
    (void)data;
    struct sample *s = wl_container_of(listener, s, destroy);
    wl_list_remove(&s->commit.link);
    wl_list_remove(&s->destroy.link);
    free(s);
}

static void created(struct wl_listener *listener, void *data) {
    (void)listener;
    struct sample *s = calloc(1, sizeof(*s));
    if (!s) return;
    s->surface = data;
    s->commit.notify = committed;
    s->destroy.notify = destroyed;
    wl_signal_add(&s->surface->commit_signal, &s->commit);
    wl_signal_add(&s->surface->destroy_signal, &s->destroy);
}

static void probe(struct weston_pointer *p) {
    struct wl_listener *listener = p->sprite ?
        wl_signal_get(&p->sprite->surface->commit_signal, committed) : NULL;
    if (!listener) {
        fprintf(stderr, "cursor none\n");
        return;
    }
    struct sample *s = wl_container_of(listener, s, commit);
    fprintf(stderr, "cursor %d %d %.0f %.0f %08x %d\n",
            s->w, s->h, p->hotspot.c.x, p->hotspot.c.y, s->first, s->equal);
}

static int dispatch(int fd, uint32_t mask, void *data) {
    (void)mask;
    struct weston_compositor *compositor = data;
    static int x = 500;
    char op;
    while (read(fd, &op, 1) == 1) {
        struct weston_seat *seat;
        wl_list_for_each(seat, &compositor->seat_list, link) {
            struct weston_pointer *pointer = weston_seat_get_pointer(seat);
            if (!pointer) continue;
            if (op == 'p') {
                probe(pointer);
            } else if (op == 'm') {
                struct timespec now;
                clock_gettime(CLOCK_MONOTONIC, &now);
                x = x == 500 ? 520 : 500;
                struct weston_coord_global coord = {.c = weston_coord(x, 360)};
                notify_motion_absolute(seat, &now, coord);
                notify_pointer_frame(seat);
            }
        }
    }
    return 0;
}

WL_EXPORT int wet_module_init(struct weston_compositor *compositor, int *argc, char *argv[]) {
    (void)argc;
    (void)argv;
    const char *dir = getenv("XDG_RUNTIME_DIR");
    const char *enable = getenv("STRATA_CURSOR_TEST");
    struct stat runtime, cwd;
    if (!enable || strcmp(enable, "1") || !dir || stat(dir, &runtime) || stat(".", &cwd)
        || runtime.st_uid != getuid() || (runtime.st_mode & 077)
        || cwd.st_dev != runtime.st_dev || cwd.st_ino != runtime.st_ino)
        return -1;
    static struct wl_listener creation = { .notify = created };
    wl_signal_add(&compositor->create_surface_signal, &creation);
    if (mkfifo("cursor.pipe", 0600) < 0) return -1;
    int fd = open("cursor.pipe", O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) return -1;
    if (!wl_event_loop_add_fd(wl_display_get_event_loop(compositor->wl_display),
                              fd, WL_EVENT_READABLE, dispatch, compositor)) {
        close(fd);
        return -1;
    }
    return 0;
}
