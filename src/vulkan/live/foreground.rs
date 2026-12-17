//! A transient, bounded upload ring for foreground sprites in the nested
//! sampled presenter. Descriptor ownership lasts until the submit fence.
use super::{Error, Frames, Presentation};
use crate::{
    shell_ui::sprites::Page,
    vulkan::{atlas, quad::TEXTURE_STRIDE, vk},
};
use std::sync::Arc;

pub(super) struct Foreground {
    frames: Frames,
    batch: atlas::Batch,
    bytes: Vec<u8>,
    prefix: usize,
    limit: usize,
    pub submitted: bool,
}

impl Foreground {
    pub fn begin(&mut self) -> Result<(&mut crate::vulkan::frames::Slot, &atlas::Batch), Error> {
        let slot = self.frames.begin()?;
        let range = self.prefix..self.batch.end;
        slot.mapped()?
            .get_mut(range.clone())
            .ok_or("missing atlas upload range")?
            .copy_from_slice(&self.bytes[range]);
        Ok((slot, &self.batch))
    }
}

impl Presentation {
    pub(crate) fn stage_sprites(
        &mut self,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
        pages: &[Arc<[Page]>; 2],
    ) -> Result<bool, Error> {
        if !self.sampled || self.client_active || pages.iter().all(|page| page.is_empty()) {
            return Ok(false);
        }
        let iter = || pages.iter().flat_map(|pages| pages.iter());
        let cap = atlas::capacity(iter())?;
        if cap > 4 * 1024 * 1024 || iter().count() > 32 {
            return Ok(false);
        }
        let prefix = self.expected.as_ref().map_or(0, Vec::len);
        let limit = prefix
            .checked_add(cap)
            .and_then(|total| total.checked_add(TEXTURE_STRIDE))
            .ok_or("foreground upload overflow")?;
        let mut state = match self
            .foreground
            .take()
            .filter(|old| old.submitted && old.prefix == prefix && old.limit >= limit)
        {
            Some(previous) => previous,
            None => {
                let d = &self.device.0;
                let frames = if self.expected.is_some() {
                    Frames::for_readback(&self.gpu, d, self.family, limit)?
                } else {
                    Frames::new(&self.gpu, d, self.family, limit)?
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
        state.batch = state.batch.stage(
            &self.gpu,
            &self.device.0,
            extent,
            iter(),
            &mut state.bytes,
            prefix,
        )?;
        state.submitted = false;
        self.foreground = Some(state);
        Ok(true)
    }
}

pub(super) fn verify(presenter: &mut Presentation) -> Result<(), Error> {
    use crate::output_damage::Region;
    use crate::shell_ui::sprites::{Image, Sprite, SpriteBatch};
    let size = presenter.size();
    let base = presenter.expected.as_ref().unwrap().clone();
    let before = presenter.partial_checks;
    let damage = Region::new((0, 76).into(), (152, 16).into());
    let mut icons = SpriteBatch::default();
    let mut ink = [104, 9, 33, 193];
    let mut image = Image::rgba(ink.repeat(80), (10, 8));
    let mut reused = 0;
    for i in 0..12 {
        if i == 6 {
            presenter.output.as_mut().unwrap().recreate = true;
            let _ = presenter.bind(size)?;
        }
        if i == 3 || i == 7 {
            ink = if i == 3 {
                [40, 102, 171, 255]
            } else {
                [29, 90, 25, 163]
            };
            image = Image::rgba(ink.repeat(80), (10, 8));
        }
        let positions = [(i * 10 - 4, 77), (i * 10 + 12, 81)];
        icons.replace(Vec::from(positions.map(|point| Sprite::at(&image, point))));
        let pages = [icons.pages(), Default::default()];
        if !presenter.stage_sprites(size, &pages)? {
            return Err("sampled sprite route unavailable".into());
        }
        let uploaded = presenter.foreground.as_ref().unwrap().batch.uploaded;
        let expected_upload = if matches!(i, 0 | 3 | 7 | 9) { 320 } else { 0 };
        if uploaded != expected_upload {
            return Err(format!(
                "sprite frame {i} transferred {uploaded} bytes, expected {expected_upload}"
            )
            .into());
        }
        let expected = presenter.expected.as_mut().unwrap();
        expected.copy_from_slice(&base);
        // An unrelated ordinary submission must discard even a queued page.
        if matches!(i, 8 | 11) {
            presenter.submit(&[damage])?;
            if presenter.foreground.is_some() {
                return Err("foreground survived a plain submission".into());
            }
            continue;
        }
        if uploaded == 0 {
            reused += 1;
        }
        for (x, y) in positions {
            for row in y..y + 8 {
                for col in x.max(0)..x + 10 {
                    let index = ((row * size.w + col) * 4) as usize;
                    let src = [ink[2], ink[1], ink[0], ink[3]];
                    for (dest, s) in expected[index..index + 4].iter_mut().zip(src) {
                        *dest = s.saturating_add(
                            ((u32::from(*dest) * (255 - u32::from(ink[3])) + 127) / 255) as u8,
                        );
                    }
                }
            }
        }
        presenter.submit_sprites(&[damage])?;
    }
    let partial = presenter.partial_checks - before;
    if partial == 0 || reused != 6 {
        return Err("missing partial repair or retained foreground".into());
    }
    eprintln!(
        "Verified 12 foreground frames ({reused} placement-only moves, {partial} partial repairs, 2 removals)"
    );
    Ok(())
}
