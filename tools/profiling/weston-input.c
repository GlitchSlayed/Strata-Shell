// Test-only Weston input source for the repeatable profile workload. Run in a
// fresh private XDG_RUNTIME_DIR. The FIFO accepts Linux keycode/state pairs.
#include <libweston/libweston.h>
#include <fcntl.h>
#include <stdint.h>
#include <sys/stat.h>
#include <unistd.h>

static int dispatch(int fd, uint32_t mask, void *data) {
    (void)mask;
    struct weston_compositor *compositor = data;
    unsigned char pair[2];
    while (read(fd, pair, sizeof pair) == sizeof pair) {
        struct weston_seat *seat;
        wl_list_for_each(seat, &compositor->seat_list, link) {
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
