// Test-only Weston input source for the repeatable profile workload. Run in a
// fresh private XDG_RUNTIME_DIR. The FIFO accepts Linux keycode/state pairs.
#include <libweston/libweston.h>
#include <fcntl.h>
#include <stdint.h>
#include <sys/stat.h>
#include <unistd.h>

#ifdef STRATA_TEST_KEYBOARD_ONLY
#include <stdlib.h>
#include <string.h>

// The headless backend's fake seat includes an on-screen cursor. A dedicated
// test keyboard leaves every host pixel available for lock comparisons.
// These are Weston 15 fixture APIs, not dependencies of the compositor.
extern void weston_seat_init(struct weston_seat *, struct weston_compositor *, const char *);
extern int weston_seat_init_keyboard(struct weston_seat *, struct xkb_keymap *);
extern void weston_seat_release(struct weston_seat *);

static struct weston_seat test_seat;
static void finish(struct wl_listener *listener, void *data) {
    (void)listener;
    (void)data;
    weston_seat_release(&test_seat);
}

static int private_keyboard(struct weston_compositor *compositor) {
    const char *dir = getenv("XDG_RUNTIME_DIR");
    const char *enable = getenv("STRATA_LOCK_TEST");
    struct stat runtime, cwd;
    if (!enable || strcmp(enable, "1") || !dir || stat(dir, &runtime) || stat(".", &cwd)
        || runtime.st_uid != getuid() || (runtime.st_mode & 077)
        || cwd.st_dev != runtime.st_dev || cwd.st_ino != runtime.st_ino
        || !wl_list_empty(&compositor->seat_list))
        return -1;
    static struct wl_listener cleanup;
    if (!weston_compositor_add_destroy_listener_once(compositor, &cleanup, finish))
        return -1;
    weston_seat_init(&test_seat, compositor, "strata-lock-test");
    return weston_seat_init_keyboard(&test_seat, NULL);
}
#endif

static int dispatch(int fd, uint32_t mask, void *data) {
    (void)mask;
    struct weston_compositor *compositor = data;
    unsigned char pair[2];
    while (read(fd, pair, sizeof pair) == sizeof pair) {
        struct weston_seat *seat;
        wl_list_for_each(seat, &compositor->seat_list, link) {
#ifdef STRATA_TEST_KEYBOARD_ONLY
            if (seat != &test_seat) continue;
#endif
            struct weston_keyboard *keyboard = weston_seat_get_keyboard(seat);
            if (keyboard) {
                struct timespec now;
                clock_gettime(CLOCK_MONOTONIC, &now);
                weston_keyboard_send_key(keyboard, &now, pair[0], pair[1]);
            }
        }
    }
    return 0;
}

WL_EXPORT int wet_module_init(struct weston_compositor *compositor,
                              int *argc, char *argv[]) {
    (void)argc;
    (void)argv;
#ifdef STRATA_TEST_KEYBOARD_ONLY
    if (private_keyboard(compositor) < 0) return -1;
#endif
    if (mkfifo("input.pipe", 0600) < 0) return -1;
    int fd = open("input.pipe", O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) return -1;
    if (!wl_event_loop_add_fd(wl_display_get_event_loop(compositor->wl_display),
                              fd, WL_EVENT_READABLE, dispatch, compositor)) {
        close(fd);
        return -1;
    }
    return 0;
}
