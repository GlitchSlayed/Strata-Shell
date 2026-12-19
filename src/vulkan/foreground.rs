//! A transient, bounded upload ring for foreground sprites in both
//! sampled presenters. Descriptor ownership lasts until the submit fence.
use super::{Error, PhysicalDevice, frames::Frames};
use crate::{
    shell_ui::sprites::Page,
    vulkan::{atlas, quad::TEXTURE_STRIDE, vk},
};
use smithay::reexports::ash::Device;

pub(super) struct Foreground {
    frames: Frames,
    pub(super) batch: atlas::Batch,
    bytes: Vec<u8>,
    prefix: usize,
    limit: usize,
    pub submitted: bool,
}

impl Foreground {
    pub fn begin(
        &mut self,
        staging_only: bool,
    ) -> Result<(&mut crate::vulkan::frames::Slot, &atlas::Batch), Error> {
        let slot = if staging_only {
            self.frames.staging()?
        } else {
            self.frames.begin()?
        };
        let range = self.prefix..self.batch.end;
        slot.mapped()?
            .get_mut(range.clone())
            .ok_or("missing atlas upload range")?
            .copy_from_slice(&self.bytes[range]);
        Ok((slot, &self.batch))
    }
}

impl Foreground {
    pub fn stage<'a>(
        current: &mut Option<Self>,
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        prefix: usize,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
        pages: impl Iterator<Item = &'a Page> + Clone,
        alpha: u8,
    ) -> Result<bool, Error> {
        if pages.clone().next().is_none() {
            return Ok(false);
        }
        let cap = atlas::capacity(pages.clone())?;
        if cap > 4 * 1024 * 1024 || pages.clone().count() > 32 {
            return Ok(false);
        }
        let limit = prefix
            .checked_add(cap)
            .and_then(|total| {
                total.checked_add(TEXTURE_STRIDE + super::sampled_present::COLOR_BYTES)
            })
            .ok_or("foreground upload overflow")?;
        let mut state = match current
            .take()
            .filter(|old| old.submitted && old.prefix == prefix && old.limit >= limit)
        {
            Some(previous) => previous,
            None => {
                let d = device;
                let frames = if prefix != 0 {
                    Frames::for_readback(gpu, d, family, limit)?
                } else {
                    Frames::new(gpu, d, family, limit)?
                };
                Foreground {
                    frames,
                    batch: Default::default(),
                    bytes: vec![0; limit],
                    prefix,
                    limit,
                    submitted: false,
                }
            }
        };
        let extent = vk::Extent2D {
            width: u32::try_from(size.w)?,
            height: u32::try_from(size.h)?,
        };
        state.batch =
            state
                .batch
                .stage(gpu, device, extent, pages, alpha, &mut state.bytes, prefix)?;
        state.submitted = false;
        *current = Some(state);
        Ok(true)
    }
}
