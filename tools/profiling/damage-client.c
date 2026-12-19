// Full-size Wayland SHM buffers for sparse updates and document scrolling.
// Send 't' followed by a newline-terminated title to update metadata without changing pixels.
// Use 'p' instead of 't' to change the title with the next paint in a single commit.
// Send a newline for each commit or burst, 'm' to request minimization, or 'q' to quit.
#define _GNU_SOURCE
#include "xdg-shell.h"
#include <inttypes.h>
#include <stdint.h>
#include <time.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>

static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm;
static struct wl_surface *surface;
static uint32_t background = 0xff181a30;
static int width = 1280, height = 720, configured;
static void ping(void *data, struct xdg_wm_base *base, uint32_t serial) {
    xdg_wm_base_pong(base, serial);
}
static const struct xdg_wm_base_listener wm_listener = { .ping = ping };
static void global(void *data, struct wl_registry *registry, uint32_t id,
                   const char *name, uint32_t version) {
    if (!strcmp(name, "wl_compositor") && version >= 4)
        compositor = wl_registry_bind(registry, id, &wl_compositor_interface, 4);
    if (!strcmp(name, "wl_shm"))
        shm = wl_registry_bind(registry, id, &wl_shm_interface, 1);
    if (!strcmp(name, "xdg_wm_base")) {
        wm = wl_registry_bind(registry, id, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(wm, &wm_listener, NULL);
    }
}
static void removed(void *data, struct wl_registry *registry, uint32_t id) {}
static const struct wl_registry_listener registry_listener = {global, removed};
static void configure(void *data, struct xdg_surface *xdg, uint32_t serial) {
    xdg_surface_ack_configure(xdg, serial);
    configured = 1;
}
static const struct xdg_surface_listener xdg_listener = {configure};
static void resize(void *data, struct xdg_toplevel *top, int32_t w, int32_t h, struct wl_array *states) {
    if (w > 0 && h > 0) { width = w; height = h; }
}
static void close_window(void *data, struct xdg_toplevel *top) { exit(0); }
static const struct xdg_toplevel_listener top_listener = { .configure = resize, .close = close_window };
static void release(void *data, struct wl_buffer *buffer) { wl_buffer_destroy(buffer); }
static const struct wl_buffer_listener buffer_listener = {release};

enum { MAX_BURST = 64 };
static unsigned completed;
static FILE *callback_trace;
static FILE *event_trace;
struct receipt {
    unsigned sequence;
    uint64_t start_us;
};
static uint64_t monotonic_us(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts)) exit(2);
    return (uint64_t)ts.tv_sec * 1000000 + ts.tv_nsec / 1000;
}
static void frame_done(void *data, struct wl_callback *callback, uint32_t time) {
    const struct receipt *receipt = data;
    unsigned sequence = receipt->sequence;
    if (sequence != completed) {
        fprintf(stderr, "Out-of-order frame callback: got %u, expected %u\n", sequence, completed);
        exit(3);
    }
    if (callback_trace) {
        fprintf(callback_trace, "%u,%" PRIu64 ",%" PRIu64 "\n", sequence, receipt->start_us, monotonic_us());
        fflush(callback_trace);
    }
    if (event_trace) {
        fprintf(event_trace, "%u,done,%" PRIu64 ",%" PRIu32 "\n", sequence, monotonic_us(), time);
        fflush(event_trace);
    }
    completed++;
    wl_callback_destroy(callback);
}
static const struct wl_callback_listener frame_listener = { .done = frame_done };

static void commit_frame(unsigned frame) {
    wl_surface_commit(surface);
    if (event_trace) {
        fprintf(event_trace, "%u,queued,%" PRIu64 ",\n", frame, monotonic_us());
        fflush(event_trace);
    }
}

enum damage_pattern { PATCHES, PANEL_HALO, STRIPS, SPACED_STRIPS, FULL_BUFFER, SCROLL, SCROLL_BANDS };

// The fixed gutters and header stay put while document rows scroll four pixels.
static void scroll_document(uint32_t *pixels, unsigned frame, int left, int top) {
    static const uint32_t colors[] = {0xff398c84, 0xffeda759, 0xff587fb1, 0xff9b72af};
    for (int y = top; y < height - top; y++) {
        unsigned line = (unsigned)(y - top) + frame * 4;
        uint32_t color = colors[(line / 16) % 4];
        for (int x = left; x < width - left; x++)
            pixels[(size_t)y * width + x] = color;
    }
}

static void paint(unsigned frame, int paired, int under_popup, enum damage_pattern pattern) {
    static int last_width, last_height;
    int full = last_width != width || last_height != height;
    last_width = width;
    last_height = height;
    size_t bytes = (size_t)width * height * 4;
    if (bytes > INT32_MAX) exit(2);
    int fd = memfd_create("strata-damage-fixture", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, bytes)) exit(2);
    uint32_t *pixels = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (pixels == MAP_FAILED) exit(2);
    for (size_t i = 0; i < bytes / 4; i++) pixels[i] = background;
    int xs[] = {width / 10, width - width / 5}, ys[] = {height / 2, height / 5};
    if (pattern == PANEL_HALO) {
        ys[0] = 2;
        ys[1] = height / 2;
    }
    if (under_popup) {
        xs[0] = width - width / 7;
        ys[0] = height / 18;
        ys[1] = height / 3;
    }
    int scrolling = pattern == SCROLL || pattern == SCROLL_BANDS;
    int left = width / 8, top = height / 8;
    if (scrolling) scroll_document(pixels, frame, left, top);
    for (unsigned i = 0; !scrolling && i < 2; i++) {
        unsigned visible = paired ? frame % 2 : ((frame + 1 - i) / 2) % 2;
        if (!visible) continue;
        for (int y = ys[i]; y < ys[i] + 60 && y < height; y++)
            for (int x = xs[i]; x < xs[i] + 60 && x < width; x++)
                if (pattern != SPACED_STRIPS || (x - xs[i]) % 15 < 5)
                    pixels[(size_t)y * width + x] = i ? 0xff00ff22 : 0xffff5000;
    }
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, bytes);
    struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, width, height, width * 4, WL_SHM_FORMAT_XRGB8888);
    wl_buffer_add_listener(buffer, &buffer_listener, NULL);
    wl_surface_attach(surface, buffer, 0, 0);
    if (full || pattern == FULL_BUFFER) {
        wl_surface_damage_buffer(surface, 0, 0, width, height);
    } else if (scrolling) {
        int bottom = height - top;
        int step = pattern == SCROLL_BANDS ? 8 : bottom - top;
        for (int y = top; y < bottom; y += step) {
            int rows = bottom - y < step ? bottom - y : step;
            wl_surface_damage_buffer(surface, left, y, width - 2 * left, rows);
        }
    } else {
        int strip = pattern == STRIPS || pattern == SPACED_STRIPS ? 5 : 60;
        int step = pattern == SPACED_STRIPS ? 15 : strip;
        for (unsigned i = 0; i < 2; i++) {
            if (paired || i == (frame + 1) % 2) {
                for (int x = 0; x < 60; x += step)
                    wl_surface_damage_buffer(surface, xs[i] + x, ys[i], strip, 60);
            }
        }
    }
    commit_frame(frame);
    wl_shm_pool_destroy(pool);
    munmap(pixels, bytes);
    close(fd);
}

int main(int argc, char **argv) {
    int front = 0, floating = 0, fullscreen = 0, initial_frame = 0;
    enum damage_pattern pattern = PATCHES;
    unsigned burst = 0;
    int paired = 0, under_popup = 0, wait_frame = 0, callback_only = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--wait-frame") && !wait_frame) wait_frame = 1;
        else if (!strcmp(argv[i], "--initial-frame") && !initial_frame) initial_frame = 1;
        else if (!strcmp(argv[i], "--callback-only") && !callback_only) callback_only = 1;
        else if (!strcmp(argv[i], "--burst") && !burst) burst = 7;
        else if (!strncmp(argv[i], "--burst-size=", 13) && !burst) {
            const char *start = argv[i] + 13;
            char *end;
            long count = strtol(start, &end, 10);
            if (end == start || *end || count < 1 || count > MAX_BURST) {
                fprintf(stderr, "expected a burst size from 1 through %d\n", MAX_BURST);
                return 2;
            }
            burst = (unsigned)count;
        }
        else if (!strcmp(argv[i], "--front")) front = 1;
        else if (!strcmp(argv[i], "--panel-halo") && pattern == PATCHES) pattern = PANEL_HALO;
        else if (!strcmp(argv[i], "--fragmented") && pattern == PATCHES) pattern = STRIPS;
        else if (!strcmp(argv[i], "--spaced-strips") && pattern == PATCHES) pattern = SPACED_STRIPS;
        else if (!strcmp(argv[i], "--scroll") && pattern == PATCHES) pattern = SCROLL;
        else if (!strcmp(argv[i], "--scroll-bands") && pattern == PATCHES) pattern = SCROLL_BANDS;
        else if (!strcmp(argv[i], "--repaint-all") && pattern == PATCHES) pattern = FULL_BUFFER;
        else if (!strcmp(argv[i], "--floating") && !fullscreen) floating = 1;
        else if (!strcmp(argv[i], "--fullscreen") && !floating) fullscreen = 1;
        else if (!strcmp(argv[i], "--paired") && !paired) paired = 1;
        else if (!strcmp(argv[i], "--paired-popup") && !paired) paired = under_popup = 1;
        else {
            fprintf(stderr, "usage: %s [--paired | --paired-popup] [--wait-frame | --initial-frame] [--callback-only] [--burst | --burst-size=N] [--front] [--floating | --fullscreen] [--panel-halo | --fragmented | --spaced-strips | --repaint-all | --scroll | --scroll-bands]\n", argv[0]);
            return 2;
        }
    }
    if (pattern == PANEL_HALO && (paired || floating || fullscreen || callback_only || burst)) return 2;
    if ((pattern == SCROLL || pattern == SCROLL_BANDS) && (paired || callback_only)) return 2;
    if (callback_only && (paired || burst)) return 2;
    if (callback_only || burst) wait_frame = 1;
    const char *trace_path = getenv("STRATA_PROFILE_CLIENT_CALLBACKS");
    if (trace_path) {
        callback_trace = fopen(trace_path, "wx");
        if (!callback_trace) { perror(trace_path); return 2; }
        fputs("frame,prepare_us,callback_us\n", callback_trace);
    }
    const char *events_path = getenv("STRATA_PROFILE_CLIENT_EVENTS");
    if (events_path) {
        if (!wait_frame) { fputs("Client event tracing requires frame callbacks\n", stderr); return 2; }
        event_trace = fopen(events_path, "wx");
        if (!event_trace) { perror(events_path); return 2; }
        fputs("frame,event,monotonic_us,server_ms\n", event_trace);
    }
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) return 1;
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    if (wl_display_roundtrip(display) < 0 || !compositor || !shm || !wm) return 1;
    surface = wl_compositor_create_surface(compositor);
    struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(wm, surface);
    xdg_surface_add_listener(xdg, &xdg_listener, NULL);
    struct xdg_toplevel *top = xdg_surface_get_toplevel(xdg);
    xdg_toplevel_add_listener(top, &top_listener, NULL);
    xdg_toplevel_set_title(top, front ? "Front window" : "Strata damage fixture");
    if (front) background = 0xff307030;
    if (floating) {
        width = 320;
        height = 180;
    } else if (fullscreen) {
        xdg_toplevel_set_fullscreen(top, NULL);
    } else {
        xdg_toplevel_set_maximized(top);
    }
    wl_surface_commit(surface);
    while (!configured) if (wl_display_dispatch(display) < 0) return 1;
    unsigned frame = 0;
    for (;;) {
        // The client keeps listener data alive until all callbacks for the burst arrive.
        struct receipt receipts[MAX_BURST];
        unsigned count = frame && burst ? burst : 1;
        const int await_callbacks = wait_frame || (initial_frame && frame == 0);
        for (unsigned i = 0; i < count; i++, frame++) {
            receipts[i] = (struct receipt){frame, callback_trace ? monotonic_us() : 0};
            if (await_callbacks) {
                struct wl_callback *callback = wl_surface_frame(surface);
                wl_callback_add_listener(callback, &frame_listener, &receipts[i]);
            }
            if (callback_only && frame > 0) commit_frame(frame);
            else paint(frame, paired, under_popup, pattern);
            if (!await_callbacks || count > 1) {
                if (wl_display_roundtrip(display) < 0) return 1;
            }
            if (i + 1 < count) usleep(8000);
        }
        while (await_callbacks && completed < frame) {
            if (wl_display_dispatch(display) < 0) return 1;
        }
        printf("paint %u %d %d\n", frame - 1, width, height);
        fflush(stdout);
        int input;
        while ((input = getchar()) == 'm' || input == 't' || input == 'p') {
            if (input == 't' || input == 'p') {
                char title[512];
                if (!fgets(title, sizeof title, stdin) || !strchr(title, '\n')) return 1;
                title[strcspn(title, "\n")] = 0;
                xdg_toplevel_set_title(top, title);
                if (input == 'p') {
                    input = '\n';
                    break;
                }
                wl_surface_commit(surface);
                if (wl_display_roundtrip(display) < 0) return 1;
                puts("title updated");
                fflush(stdout);
                continue;
            }
            xdg_toplevel_set_minimized(top);
            if (wl_display_roundtrip(display) < 0) return 1;
            puts("minimize requested");
            fflush(stdout);
        }
        if (input != '\n') break;
    }
    wl_display_disconnect(display);
}
