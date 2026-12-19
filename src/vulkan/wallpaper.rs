//! One immutable wallpaper image per output. Its initial transfer shares the
//! first client submission, including its completion fence.
use super::{
    Error, PhysicalDevice, frames::Frames, quad::Sample, sampled_present::Client, texture::Source,
    vk,
};
use crate::wallpaper::Background;
use smithay::reexports::ash::Device;

pub(super) struct Wallpaper {
    pub key: Background,
    source: Source,
    sample: Sample,
    pending: Option<(Frames, vk::Buffer)>,
}

impl Wallpaper {
    pub fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        key: &Background,
    ) -> Result<Self, Error> {
        let (bytes, extent) = key.selection.pixels(key.light, key.viewport)?;
        let (w, h) = extent;
        let limit = gpu.limits().max_image_dimension2_d;
        if w <= 0
            || h <= 0
            || w as u32 > limit
            || h as u32 > limit
            || bytes.len() > 64 * 1024 * 1024
            || bytes.len() != w as usize * h as usize * 4
        {
            return Err("unsupported wallpaper extent".into());
        }
        let mut source = Source::rgba(
            gpu,
            device,
            vk::Extent2D {
                width: w as u32,
                height: h as u32,
            },
        )?;
        if !source.select_filter(gpu, true)? {
            return Err("wallpaper requires linear filtering".into());
        }
        let mut frames = Frames::single_upload(gpu, device, family, bytes.len())?;
        let slot = frames.staging()?;
        slot.mapped()?[..bytes.len()].copy_from_slice(bytes.as_ref());
        slot.flush(device)?;
        let buffer = slot.staging;
        let crop = crate::wallpaper::crop(extent, key.logical);
        let sample = Sample {
            bounds: vk::Rect2D::default().extent(vk::Extent2D {
                width: key.destination.0.max(key.viewport.0) as u32,
                height: key.destination.1.max(key.viewport.1) as u32,
            }),
            origin: [
                (crop.loc.x / w as f64) as f32,
                (crop.loc.y / h as f64) as f32,
            ],
            dx: [(crop.size.w / w as f64) as f32, 0.],
            dy: [0., (crop.size.h / h as f64) as f32],
            opacity: 1.,
        };
        Ok(Self {
            key: key.clone(),
            source,
            sample,
            pending: Some((frames, buffer)),
        })
    }

    pub fn layer(&self) -> Client<'_> {
        Client::Wallpaper(
            &self.source,
            self.sample,
            self.pending.as_ref().map(|(_, buffer)| *buffer),
        )
    }

    pub fn pending_upload(&self) -> bool {
        self.pending.is_some()
    }

    pub fn presented(&mut self) {
        self.pending = None;
    }
}
