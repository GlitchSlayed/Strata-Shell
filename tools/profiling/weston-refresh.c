// Advertise synthetic wl_output rates to clients of an isolated Weston test seat.
#include <fcntl.h>
#include <libweston/libweston.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>

static int announce(int fd, uint32_t mask, void *data) {
    (void)mask;
    struct weston_compositor *compositor = data;
    int32_t rate;
    while (read(fd, &rate, sizeof(rate)) == sizeof(rate)) {
        if (rate < 0) continue;
        struct weston_head *head;
        wl_list_for_each(head, &compositor->head_list, compositor_link) {
            if (!head->output || !head->output->current_mode) continue;
            struct weston_mode *mode = head->output->current_mode;
            struct wl_resource *resource;
            wl_resource_for_each(resource, &head->resource_list) {
                wl_output_send_mode(resource, WL_OUTPUT_MODE_CURRENT | WL_OUTPUT_MODE_PREFERRED,
                                    mode->width, mode->height, rate);
                if (wl_resource_get_version(resource) >= 2) wl_output_send_done(resource);
            }
        }
    }
    return 0;
}

WL_EXPORT int wet_module_init(struct weston_compositor *compositor, int *argc, char **argv) {
    (void)argc;
    (void)argv;
    const char *runtime = getenv("XDG_RUNTIME_DIR");
    char path[4096];
    if (!runtime) return -1;
    int length = snprintf(path, sizeof(path), "%s/refresh.pipe", runtime);
    if (length < 0 || (size_t)length >= sizeof(path)) return -1;
    if (mkfifo(path, 0600) < 0) return -1;
    int fd = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) return -1;
    if (!wl_event_loop_add_fd(wl_display_get_event_loop(compositor->wl_display),
                              fd, WL_EVENT_READABLE, announce, compositor)) {
        close(fd);
        return -1;
    }
    return 0;
}
