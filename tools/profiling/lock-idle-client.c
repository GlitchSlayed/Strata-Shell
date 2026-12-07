// Private session-lock client for profile-lock-idle.py.
#define _GNU_SOURCE
#include "lock.h"
#include <wayland-client.h>
#include <fcntl.h>
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct wl_subcompositor *subcompositor;
static struct wl_surface *child[2];
static bool translucent_root, translucent_children;
static struct wl_subsurface *child_role[2];
static int batch_size, callbacks_left, damage_batch_size, damage_left;
static unsigned paint_index;
static struct wl_output *output;
static struct ext_session_lock_manager_v1 *manager;
static struct wl_surface *surface;
static struct ext_session_lock_surface_v1 *role;
static int width, height;
static bool confirmed;
static uint32_t color = 0x244c77;
static FILE *events;

static void require(bool ok, const char *operation) {
    if (!ok) {
        fprintf(stderr, "lock-idle-client: %s failed\n", operation);
        exit(EXIT_FAILURE);
    }
}

static void global(void *data, struct wl_registry *registry, uint32_t id,
                   const char *name, uint32_t version) {
    if (!strcmp(name, "wl_compositor"))
        compositor = wl_registry_bind(registry, id, &wl_compositor_interface, 1);
    else if (!strcmp(name, "wl_subcompositor"))
        subcompositor = wl_registry_bind(registry, id, &wl_subcompositor_interface, 1);
    else if (!strcmp(name, "wl_output") && !output)
        output = wl_registry_bind(registry, id, &wl_output_interface, 1);
    else if (!strcmp(name, "wl_shm"))
        shm = wl_registry_bind(registry, id, &wl_shm_interface, 1);
    else if (!strcmp(name, "ext_session_lock_manager_v1"))
        manager = wl_registry_bind(registry, id, &ext_session_lock_manager_v1_interface, 1);
}
static void gone(void *data, struct wl_registry *registry, uint32_t id) {}
static const struct wl_registry_listener registry_listener = { global, gone };

static void locked(void *data, struct ext_session_lock_v1 *lock) {
    confirmed = true;
    fputs("locked\n", events);
}
static void finished(void *data, struct ext_session_lock_v1 *lock) {
    exit(EXIT_FAILURE);
}
static const struct ext_session_lock_v1_listener lock_listener = { locked, finished };

static void commit(void);
static void paint_child(void);

static void done(void *data, struct wl_callback *callback, uint32_t ms) {
    fprintf(events, "frame %u %d %d\n", ms, width, height);
    wl_callback_destroy(callback);
    if (callbacks_left > 0) {
        callbacks_left--;
        commit();
    } else if (damage_left > 0) {
        damage_left--;
        paint_child();
    }
}
static const struct wl_callback_listener callback_listener = { done };

static void commit(void) {
    struct wl_callback *callback = wl_surface_frame(surface);
    wl_callback_add_listener(callback, &callback_listener, NULL);
    wl_surface_commit(surface);
}
static void released(void *data, struct wl_buffer *buffer) {
    wl_buffer_destroy(buffer);
}
static const struct wl_buffer_listener buffer_listener = { released };

static void attach_color(struct wl_surface *target, int w, int h, uint32_t rgb) {
    size_t bytes = 4UL * w * h;
    int fd = memfd_create("lock-idle-pixels", MFD_CLOEXEC);
    require(fd >= 0 && ftruncate(fd, bytes) == 0, "allocate SHM");
    uint32_t *pixels = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    require(pixels != MAP_FAILED, "map SHM");
    bool translucent = target == surface ? translucent_root : translucent_children;
    uint32_t pixel = rgb;
    if (translucent) {
        pixel = 0x80000000u;
        for (unsigned shift = 0; shift < 24; shift += 8) {
            unsigned channel = (rgb >> shift) & 255;
            pixel |= ((channel * 128 + 127) / 255) << shift;
        }
    }
    for (size_t i = 0; i < bytes / 4; i++) pixels[i] = pixel;

    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, bytes);
    struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, w, h,
                                                        w * 4, translucent ? WL_SHM_FORMAT_ARGB8888 : WL_SHM_FORMAT_XRGB8888);
    wl_buffer_add_listener(buffer, &buffer_listener, NULL);
    wl_shm_pool_destroy(pool);
    munmap(pixels, bytes);
    close(fd);
    wl_surface_attach(target, buffer, 0, 0);
    wl_surface_damage(target, 0, 0, w, h);
}

static void paint(void) {
    attach_color(surface, width, height, color);
    commit();
}

static void map_children(void) {
    require(subcompositor != NULL, "bind subcompositor");
    for (int i = 0; i < 2; i++) {
        if (!child[i]) {
            child[i] = wl_compositor_create_surface(compositor);
            child_role[i] = wl_subcompositor_get_subsurface(subcompositor, child[i], surface);
        }
        if (i) wl_subsurface_place_above(child_role[i], child[0]);
        wl_subsurface_set_position(child_role[i], 16 + 16 * i, 24 + 12 * i);
        attach_color(child[i], 64, 48, i ? 0x563a8f : 0x2b955f);
        wl_surface_commit(child[i]);
    }
    paint_index = 0;
    commit();
}

static void paint_child(void) {
    static const uint32_t colors[] = {0xe78236, 0x288ed4, 0x2b955f, 0x563a8f};
    unsigned i = paint_index % 2;
    attach_color(child[i], 64, 48, colors[paint_index % 4]);
    wl_surface_commit(child[i]);
    paint_index++;
    commit();
}

static void configure(void *data, struct ext_session_lock_surface_v1 *lock_surface,
                      uint32_t serial, uint32_t w, uint32_t h) {
    require(w && h && (uint64_t)w * h <= INT32_MAX / 4, "SHM dimensions");
    ext_session_lock_surface_v1_ack_configure(lock_surface, serial);
    width = w;
    height = h;
    paint();
}
static const struct ext_session_lock_surface_v1_listener surface_listener = { configure };

int main(void) {
    const char *alpha = getenv("STRATA_TEST_LOCK_ALPHA");
    translucent_root = alpha && (!strcmp(alpha, "root") || !strcmp(alpha, "all"));
    translucent_children = alpha && (!strcmp(alpha, "children") || !strcmp(alpha, "all"));
    const char *log_path = getenv("STRATA_TEST_LOCK_EVENTS");
    const char *commands_path = getenv("STRATA_TEST_LOCK_COMMANDS");
    require(getenv("WAYLAND_SOCKET") && log_path && commands_path, "private locker environment");
    const char *count = getenv("STRATA_TEST_LOCK_FRAMES");
    batch_size = count ? atoi(count) : 0;
    count = getenv("STRATA_TEST_LOCK_DAMAGE_FRAMES");
    damage_batch_size = count ? atoi(count) : 0;
    events = fopen(log_path, "a");
    require(events != NULL, "open event log");
    setbuf(events, NULL);

    struct wl_display *display = wl_display_connect(NULL);
    require(display != NULL, "connect to compositor");
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    require(wl_display_roundtrip(display) >= 0 && compositor && output && shm && manager, "bind globals");
    struct ext_session_lock_v1 *lock = ext_session_lock_manager_v1_lock(manager);
    ext_session_lock_v1_add_listener(lock, &lock_listener, NULL);
    while (!confirmed) require(wl_display_dispatch(display) >= 0, "lock confirmation");

    int commands = open(commands_path, O_RDONLY | O_CLOEXEC);
    require(commands >= 0, "open commands");
    struct pollfd fds[] = {{wl_display_get_fd(display), POLLIN, 0}, {commands, POLLIN, 0}};
    for (;;) {
        require(wl_display_dispatch_pending(display) >= 0 && wl_display_flush(display) >= 0, "dispatch");
        require(poll(fds, 2, -1) > 0, "poll");
        if (fds[0].revents) require(wl_display_dispatch(display) >= 0, "receive events");
        if (!fds[1].revents) continue;
        char command;
        require(read(commands, &command, 1) == 1, "read command");
        switch (command) {
        case 'm':
            surface = wl_compositor_create_surface(compositor);
            role = ext_session_lock_v1_get_lock_surface(lock, surface, output);
            ext_session_lock_surface_v1_add_listener(role, &surface_listener, NULL);
            break;
        case 'p':
            color = 0xb25327;
            paint();
            break;
        case 'c':
            commit();
            break;
        case 'b':
            require(batch_size > 0, "callback batch size");
            callbacks_left = batch_size - 1;
            commit();
            break;
        case 'l':
            require(damage_batch_size > 0, "damage batch size");
            damage_left = damage_batch_size - 1;
            paint_child();
            break;
        case 'n':
            paint_child();
            break;
        case 's':
            map_children();
            break;
        case 'h':
            for (int i = 0; i < 2; i++)
                wl_subsurface_set_position(child_role[i], width + 10, height + 10);
            commit();
            break;
        case 'g':
            wl_subsurface_set_position(child_role[0], 24, 28);
            commit();
            break;
        case 'z':
            wl_subsurface_place_above(child_role[0], child[1]);
            commit();
            break;
        case 'a':
            wl_surface_damage(child[1], 1, 1, 5, 5);
            wl_surface_commit(child[1]);
            commit();
            break;
        case 'e':
            for (int i = 0; i < 2; i++) {
                wl_surface_attach(child[i], NULL, 0, 0);
                wl_surface_commit(child[i]);
            }
            commit();
            break;
        case 'd':
            ext_session_lock_surface_v1_destroy(role);
            wl_surface_destroy(surface);
            break;
        case 'u':
            ext_session_lock_v1_unlock_and_destroy(lock);
            require(wl_display_roundtrip(display) >= 0, "unlock");
            wl_display_disconnect(display);
            close(commands);
            fclose(events);
            return EXIT_SUCCESS;
        default:
            return EXIT_FAILURE;
        }
    }
}
