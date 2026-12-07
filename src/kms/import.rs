//! Import a linux-dmabuf plane layout into a framebuffer on a private KMS file description.
use super::{Card, frame::Framebuffer};
use smithay::{
    backend::allocator::{Buffer, Modifier, dmabuf::Dmabuf},
    reexports::drm::{
        buffer::{self, PlanarBuffer},
        control::{Device, FbCmd2Flags},
    },
};
use std::io;

struct Planes<'a> {
    device: &'a Card,
    layout: &'a Dmabuf,
    _exclusive: std::sync::MutexGuard<'a, ()>,
    handles: [Option<buffer::Handle>; 4],
    strides: [u32; 4],
    offsets: [u32; 4],
}
impl<'a> Planes<'a> {
    fn new(device: &'a Card, layout: &'a Dmabuf) -> Self {
        // Other PRIME imports sharing this private file description must wait
        // until ADDFB2 has taken references and the transient handles are closed.
        Self {
            device,
            layout,
            _exclusive: device.imports.lock().unwrap_or_else(|e| e.into_inner()),
            handles: [None; 4],
            strides: [0; 4],
            offsets: [0; 4],
        }
    }
    fn import_handles(&mut self) -> io::Result<()> {
        for (i, ((fd, stride), offset)) in self
            .layout
            .handles()
            .zip(self.layout.strides())
            .zip(self.layout.offsets())
            .enumerate()
        {
            self.handles[i] = Some(self.device.prime_fd_to_buffer(fd)?);
            self.strides[i] = stride;
            self.offsets[i] = offset;
        }
        Ok(())
    }
}
impl PlanarBuffer for Planes<'_> {
    fn size(&self) -> (u32, u32) {
        (self.layout.width(), self.layout.height())
    }
    fn format(&self) -> buffer::DrmFourcc {
        self.layout.format().code
    }
    fn modifier(&self) -> Option<Modifier> {
        let modifier = self.layout.format().modifier;
        (modifier != Modifier::Invalid).then_some(modifier)
    }
    fn handles(&self) -> [Option<buffer::Handle>; 4] {
        self.handles
    }
    fn pitches(&self) -> [u32; 4] {
        self.strides
    }
    fn offsets(&self) -> [u32; 4] {
        self.offsets
    }
}
impl Drop for Planes<'_> {
    fn drop(&mut self) {
        // PRIME may return the same GEM handle for multiple plane descriptors.
        for (i, entry) in self.handles.iter().enumerate() {
            if let Some(handle) = entry
                && !self.handles[..i].contains(entry)
            {
                let _ = self.device.close_buffer(*handle);
            }
        }
    }
}
impl<'a> Framebuffer<'a> {
    pub(super) fn import(device: &'a Card, layout: &Dmabuf) -> io::Result<Self> {
        Ok(Self {
            device,
            id: import_id(device, layout)?,
            size: (layout.width(), layout.height()),
        })
    }
}

pub(super) fn import_id(
    device: &Card,
    layout: &Dmabuf,
) -> io::Result<smithay::reexports::drm::control::framebuffer::Handle> {
    if layout.size().w <= 0 || layout.size().h <= 0 || !(1..=4).contains(&layout.num_planes()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid DMA-BUF dimensions or plane count",
        ));
    }
    if !layout.flags().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "KMS probe requires a progressive, non-inverted buffer",
        ));
    }
    let mut planes = Planes::new(device, layout);
    planes.import_handles()?;
    let flags = if planes.modifier().is_some() {
        FbCmd2Flags::MODIFIERS
    } else {
        FbCmd2Flags::empty()
    };
    device.add_planar_framebuffer(&planes, flags)
}

#[cfg(test)]
mod tests;

// GETFB2 returns new GEM handles. Close each distinct handle before checking the
// read-back layout so even a failed assertion leaves no handle outstanding.
#[cfg(test)]
pub(super) fn verify_framebuffer(
    card: &Card,
    fb: &Framebuffer<'_>,
    layout: &Dmabuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let _lock = card.imports.lock().unwrap();
    let info = card.get_planar_framebuffer(fb.id)?;
    let handles = info.buffers();
    for (i, entry) in handles.iter().enumerate() {
        if let Some(h) = entry
            && !handles[..i].contains(entry)
        {
            card.close_buffer(*h)?;
        }
    }
    let count = layout.num_planes();
    assert_eq!(info.size(), (layout.width(), layout.height()));
    assert_eq!(info.pixel_format(), layout.format().code);
    assert_eq!(
        &info.offsets()[..count],
        layout.offsets().collect::<Vec<_>>()
    );
    assert_eq!(
        &info.pitches()[..count],
        layout.strides().collect::<Vec<_>>()
    );
    if layout.format().modifier != Modifier::Invalid {
        assert_eq!(info.modifier(), Some(layout.format().modifier));
    }
    eprintln!(
        "GETFB2 {:?} {}x{} pitches {:?} offsets {:?}",
        info.pixel_format(),
        layout.width(),
        layout.height(),
        &info.pitches()[..count],
        &info.offsets()[..count]
    );
    Ok(())
}
