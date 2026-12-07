// Read damage blob payloads from the current planes of a dedicated DRM test card.
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

static int inspect(int fd, const drmModePlane *plane, int retry_stale) {
    drmModeObjectProperties *props = drmModeObjectGetProperties(fd, plane->plane_id, DRM_MODE_OBJECT_PLANE);
    if (!props) {
        perror("read plane properties");
        return 1;
    }
    uint32_t id = 0;
    int supported = 0;
    for (uint32_t i = 0; i < props->count_props; i++) {
        drmModePropertyRes *prop = drmModeGetProperty(fd, props->props[i]);
        if (!prop) {
            perror("read property");
            drmModeFreeObjectProperties(props);
            return 1;
        }
        if (strcmp(prop->name, "FB_DAMAGE_CLIPS") == 0) {
            id = props->prop_values[i];
            supported = 1;
        }
        drmModeFreeProperty(prop);
    }
    drmModeFreeObjectProperties(props);
    drmModePropertyBlobRes *blob = id ? drmModeGetPropertyBlob(fd, id) : NULL;
    if (id && !blob && errno == ENOENT && retry_stale) {
        // The framebuffer console can update its cursor between these two ioctls.
        return -EAGAIN;
    }
    if (id && (!blob || blob->length % sizeof(struct drm_mode_rect))) {
        if (blob) {
            fprintf(stderr, "damage blob %u has %u bytes\n", id, blob->length);
            drmModeFreePropertyBlob(blob);
        } else {
            fprintf(stderr, "damage blob %u: %s\n", id, strerror(errno));
        }
        return 1;
    }
    printf("{\"plane\":%u,\"crtc\":%u,\"fb\":%u,\"supported\":%s,\"blob\":%u,\"rects\":[",
           plane->plane_id, plane->crtc_id, plane->fb_id, supported ? "true" : "false", id);
    if (blob) {
        const struct drm_mode_rect *rects = blob->data;
        for (size_t i = 0; i < blob->length / sizeof(*rects); i++) {
            printf("%s[%d,%d,%d,%d]", i ? "," : "", rects[i].x1, rects[i].y1, rects[i].x2, rects[i].y2);
        }
        drmModeFreePropertyBlob(blob);
    }
    return puts("]}") == EOF;
}

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: %s DRM_CARD\n", argv[0]);
        return 2;
    }
    int fd = open(argv[1], O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        perror(argv[1]);
        return 1;
    }
    if (drmSetClientCap(fd, DRM_CLIENT_CAP_ATOMIC, 1)) {
        perror("enable atomic DRM properties");
        close(fd);
        return 1;
    }
    drmModePlaneRes *planes = drmModeGetPlaneResources(fd);
    if (!planes) {
        perror("enumerate planes");
        close(fd);
        return 1;
    }
    int status = 0;
    for (uint32_t i = 0; !status && i < planes->count_planes; i++) {
        drmModePlane *plane = drmModeGetPlane(fd, planes->planes[i]);
        if (!plane) {
            perror("read plane");
            status = 1;
            break;
        }
        if (plane->crtc_id && plane->fb_id) {
            for (int attempt = 0; attempt < 3; attempt++) {
                status = inspect(fd, plane, attempt < 2);
                if (status != -EAGAIN) break;
            }
        }
        drmModeFreePlane(plane);
    }
    drmModeFreePlaneResources(planes);
    close(fd);
    return status;
}
