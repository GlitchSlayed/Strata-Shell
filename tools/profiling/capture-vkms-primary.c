// Read an active linear XRGB plane on a dedicated VKMS, virtio-gpu or Cirrus test card.
// GETFB2 needs DRM master or CAP_SYS_ADMIN. Output is a binary RGB PPM.
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>
#include <drm_fourcc.h>

static uint32_t active_fb(int fd, uint32_t selector) {
    drmModePlaneRes *planes = drmModeGetPlaneResources(fd);
    if (!planes) return 0;
    uint32_t id = 0;
    for (unsigned int i = 0; i < planes->count_planes; ++i) {
        if (selector && planes->planes[i] != selector) continue;
        drmModePlane *plane = drmModeGetPlane(fd, planes->planes[i]);
        if (!plane) { id = 0; break; }
        if (plane->crtc_id && plane->fb_id) {
            if (id) {
                drmModeFreePlane(plane);
                id = 0;
                break;
            }
            id = plane->fb_id;
        }
        drmModeFreePlane(plane);
    }
    drmModeFreePlaneResources(planes);
    return id;
}

static int capture(int fd, uint32_t selector) {
    drmVersion *version = drmGetVersion(fd);
    int virtual_card = version && (!strcmp(version->name, "vkms") ||
                                   !strcmp(version->name, "virtio_gpu") ||
                                   !strcmp(version->name, "cirrus"));
    drmFreeVersion(version);
    if (!virtual_card || drmSetClientCap(fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1)) return 1;
    uint32_t id = active_fb(fd, selector);
    if (!id) return 1;
    drmModeFB2 *fb = drmModeGetFB2(fd, id);
    if (!fb) return 1;
    uint64_t offset, len = (uint64_t)fb->pitches[0] * fb->height + fb->offsets[0];
    int status = 1;
    if (!fb->handles[0] || fb->pixel_format != DRM_FORMAT_XRGB8888 ||
        fb->modifier != DRM_FORMAT_MOD_LINEAR || (uint64_t)fb->width * 4 > fb->pitches[0] ||
        !len || len > SIZE_MAX || drmModeMapDumbBuffer(fd, fb->handles[0], &offset)) goto done;
    unsigned char *map = mmap(NULL, (size_t)len, PROT_READ, MAP_SHARED, fd, offset);
    if (map == MAP_FAILED) goto done;
    printf("P6\n%u %u\n255\n", fb->width, fb->height);
    for (unsigned int y = 0; y < fb->height; ++y) {
        const unsigned char *pixel = map + fb->offsets[0] + (size_t)y * fb->pitches[0];
        for (unsigned int x = 0; x < fb->width; ++x, pixel += 4) {
            putchar(pixel[2]);
            putchar(pixel[1]);
            putchar(pixel[0]);
        }
    }
    status = fflush(stdout) || ferror(stdout);
    munmap(map, (size_t)len);
done:
    drmModeFreeFB2(fb);
    return status;
}

int main(int argc, char **argv) {
    uint32_t selector = 0;
    if (argc < 2 || argc > 3) { fprintf(stderr, "Usage: capture-vkms-primary CARD [PLANE_ID]\n"); return 2; }
    if (argc == 3) {
        char *end;
        errno = 0;
        unsigned long value = strtoul(argv[2], &end, 10);
        if (errno || *end || !value || value > UINT32_MAX || argv[2][0] == '-') return 2;
        selector = (uint32_t)value;
    }
    int fd = open(argv[1], O_RDONLY | O_CLOEXEC);
    if (fd < 0) { perror(argv[1]); return 1; }
    int status = capture(fd, selector);
    if (status) fprintf(stderr, "Cannot identify or capture the requested virtual DRM plane on %s\n", argv[1]);
    close(fd);
    return status;
}
