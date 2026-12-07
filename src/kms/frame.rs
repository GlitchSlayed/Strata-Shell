//! Constructs complete KMS plane requests. The check uses TEST_ONLY for every submission.
use super::{Card, Properties};
use smithay::backend::allocator::{
    Fourcc, Modifier,
    dmabuf::{Dmabuf, DmabufFlags},
};
use smithay::reexports::drm::{
    self,
    buffer::Buffer,
    control::{
        self, AtomicCommitFlags, Device, ResourceHandle, atomic::AtomicModeReq, crtc, framebuffer,
        plane,
    },
};
use smithay::utils::{Buffer as BufferCoords, Rectangle};
use std::{io, os::fd::OwnedFd};

pub(super) fn rgb_layout(
    fd: OwnedFd,
    size: (u32, u32),
    pitch: u32,
    offset: u32,
) -> io::Result<Dmabuf> {
    let width = i32::try_from(size.0).map_err(io::Error::other)?;
    let height = i32::try_from(size.1).map_err(io::Error::other)?;
    let mut builder = Dmabuf::builder(
        (width, height),
        Fourcc::Xrgb8888,
        Modifier::Invalid,
        DmabufFlags::empty(),
    );
    builder.add_plane(fd, offset, pitch);
    builder
        .build()
        .ok_or_else(|| io::Error::other("Missing RGB plane"))
}

/// The framebuffer holds the imported GEM object after the temporary handles close.
pub(super) struct Framebuffer<'a> {
    pub(super) device: &'a Card,
    pub id: framebuffer::Handle,
    pub size: (u32, u32),
}
impl<'a> Framebuffer<'a> {
    pub fn prime_rgb(device: &'a Card, producer: &Card, size: (u32, u32)) -> io::Result<Self> {
        let storage = producer.create_dumb_buffer(size, Fourcc::Xrgb8888, 32)?;
        let fd = producer.buffer_to_prime_fd(storage.handle(), drm::CLOEXEC | drm::RDWR);
        let pitch = storage.pitch();
        producer.destroy_dumb_buffer(storage)?;
        Self::import(device, &rgb_layout(fd?, size, pitch, 0)?)
    }
}
impl Drop for Framebuffer<'_> {
    fn drop(&mut self) {
        let _ = self.device.destroy_framebuffer(self.id);
    }
}

pub(super) struct ModeBlob<'a> {
    device: &'a Card,
    pub id: u64,
}
impl<'a> ModeBlob<'a> {
    pub fn new(device: &'a Card, mode: control::Mode) -> io::Result<Self> {
        Ok(Self {
            device,
            id: device
                .create_property_blob(&mode)?
                .as_blob()
                .expect("created DRM blob"),
        })
    }
}
impl Drop for ModeBlob<'_> {
    fn drop(&mut self) {
        let _ = self.device.destroy_property_blob(self.id);
    }
}

pub(super) fn set<H: ResourceHandle>(
    req: &mut AtomicModeReq,
    handle: H,
    props: &Properties,
    name: &str,
    value: u64,
) -> io::Result<()> {
    let prop = props.get(name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("Missing KMS property {name}"),
        )
    })?;
    req.add_raw_property(handle.into(), prop.0, value);
    Ok(())
}

pub(super) fn attach(
    req: &mut AtomicModeReq,
    plane: plane::Handle,
    props: &Properties,
    crtc: crtc::Handle,
    buffer: &Framebuffer<'_>,
    position: (u32, u32),
    destination_size: (u32, u32),
) -> io::Result<()> {
    attach_id(
        req,
        plane,
        props,
        crtc,
        buffer.id,
        Rectangle::from_size(buffer.size.into()),
        position,
        destination_size,
    )
}

pub(super) fn attach_id(
    req: &mut AtomicModeReq,
    plane: plane::Handle,
    props: &Properties,
    crtc: crtc::Handle,
    fb: framebuffer::Handle,
    source: Rectangle<u32, BufferCoords>,
    position: (u32, u32),
    destination_size: (u32, u32),
) -> io::Result<()> {
    for (name, value) in [
        ("FB_ID", u32::from(fb) as u64),
        ("CRTC_ID", u32::from(crtc) as u64),
        ("SRC_X", u64::from(source.loc.x) << 16),
        ("SRC_Y", u64::from(source.loc.y) << 16),
        ("SRC_W", u64::from(source.size.w) << 16),
        ("SRC_H", u64::from(source.size.h) << 16),
        ("CRTC_X", position.0.into()),
        ("CRTC_Y", position.1.into()),
        ("CRTC_W", destination_size.0.into()),
        ("CRTC_H", destination_size.1.into()),
    ] {
        set(req, plane, props, name, value)?;
    }
    // A previous frame may have used a crop, rotation or global alpha.
    if props.contains_key("rotation") {
        set(req, plane, props, "rotation", 1)?;
    }
    if props.contains_key("alpha") {
        set(req, plane, props, "alpha", u16::MAX.into())?;
    }
    if props.contains_key("FB_DAMAGE_CLIPS") {
        set(req, plane, props, "FB_DAMAGE_CLIPS", 0)?;
    }
    Ok(())
}
pub(super) fn validate(device: &Card, req: AtomicModeReq) -> io::Result<()> {
    device.atomic_commit(
        AtomicCommitFlags::TEST_ONLY | AtomicCommitFlags::ALLOW_MODESET,
        req,
    )
}
