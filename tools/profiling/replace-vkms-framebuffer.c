// Hold a temporary framebuffer as a different DRM owner so a native session
// can exercise loss of its saved plane state. Run only on a dedicated VKMS VM.
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    int fd = open(argv[1], O_RDWR | O_CLOEXEC);
    if (fd < 0) { perror("open"); return 1; }
    drmVersion *driver = drmGetVersion(fd);
    int is_vkms = driver && !strcmp(driver->name, "vkms");
    drmFreeVersion(driver);
    if (!is_vkms || drmSetMaster(fd)) return 1;
    drmModeRes *resources = drmModeGetResources(fd);
    if (!resources || resources->count_crtcs != 1 || resources->count_connectors != 1)
        return 1;
    uint32_t connector = resources->connectors[0];
    drmModeCrtc *crtc = drmModeGetCrtc(fd, resources->crtcs[0]);
    if (!crtc || !crtc->mode_valid || !crtc->buffer_id) return 1;
    uint32_t handle, pitch, fb;
    uint64_t bytes;
    if (drmModeCreateDumbBuffer(fd, crtc->width, crtc->height, 32, 0, &handle, &pitch, &bytes) ||
        drmModeAddFB(fd, crtc->width, crtc->height, 24, 32, pitch, handle, &fb) ||
        drmModeSetCrtc(fd, crtc->crtc_id, fb, 0, 0, &connector, 1, &crtc->mode))
        return 1;
    int failed = drmDropMaster(fd) != 0;
    if (!failed) { puts("temporary framebuffer active"); fflush(stdout); }
    int command;
    while (!failed && (command = getchar()) != EOF && command != 'q') {
        if (command != 'x') continue;
        if (!fb || drmModeRmFB(fd, fb)) { failed = 1; break; }
        fb = 0;
        puts("saved framebuffer removed"); fflush(stdout);
    }
    if (drmSetMaster(fd) || drmModeSetCrtc(fd, crtc->crtc_id, crtc->buffer_id,
        crtc->x, crtc->y, &connector, 1, &crtc->mode)) {
        perror("restore original VKMS CRTC");
        return 1;
    }
    if (fb) drmModeRmFB(fd, fb);
    drmModeDestroyDumbBuffer(fd, handle);
    drmModeFreeCrtc(crtc);
    drmModeFreeResources(resources);
    close(fd);
    return failed;
}
