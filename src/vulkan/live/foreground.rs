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
            .and_then(|total| total.checked_add(TEXTURE_STRIDE + super::COLOR_BYTES))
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
    let damage = Region::new((0, 40).into(), (152, 52).into());
    let mut text = crate::typography::Typography::default();
    let mut glyphs = SpriteBatch::default();
    let mut layer = crate::output_scale::Raster::new((80, 72), 1.);
    let mut glyph_bytes = 0;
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
        let mut caption = Vec::new();
        if !text.caption_sprites(
            &layer,
            (0, 40, 80, 32),
            (24 + i * 2, 46),
            "AAA",
            10.,
            [241, 232, 207, 239],
            &mut caption,
        ) || caption.is_empty()
        {
            return Err("missing foreground glyphs".into());
        }
        let expected = presenter.expected.as_mut().unwrap();
        expected.copy_from_slice(&base);
        let remove = matches!(i, 8 | 11);
        if !remove {
            // Blend each glyph independently so overlapping edges round once per draw.
            for sprite in &caption {
                layer.fill(0);
                sprite.paint(&mut layer);
                for (index, pixel) in layer.chunks_exact(4).enumerate() {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let offset = ((index / 80) * size.w as usize + index % 80) * 4;
                    for (dest, src) in expected[offset..offset + 4]
                        .iter_mut()
                        .zip([pixel[2], pixel[1], pixel[0], pixel[3]])
                    {
                        *dest = src.saturating_add(
                            ((u32::from(*dest) * (255 - u32::from(pixel[3])) + 127) / 255) as u8,
                        );
                    }
                }
            }
            if *expected == base {
                return Err("empty caption raster".into());
            }
        }
        glyphs.replace(caption);
        let pages = [icons.pages(), glyphs.pages()];
        if !presenter.stage_sprites(size, &pages)? {
            return Err("sampled sprite route unavailable".into());
        }
        let uploaded = presenter.foreground.as_ref().unwrap().batch.uploaded;
        let expected_upload = if matches!(i, 0 | 3 | 7 | 9) { 320 } else { 0 };
        if i == 0 {
            glyph_bytes = uploaded
                .checked_sub(320)
                .filter(|n| *n > 0)
                .ok_or("missing glyph upload")?;
        }
        let expected_upload = expected_upload + if matches!(i, 0 | 9) { glyph_bytes } else { 0 };
        if uploaded != expected_upload {
            return Err(format!(
                "sprite frame {i} transferred {uploaded} bytes, expected {expected_upload}"
            )
            .into());
        }

        // Both ordinary and protected submissions must discard queued pages.
        if remove {
            if i == 11 {
                let color = super::OutputColor::new(100, Some(4000));
                let [_, green, blue, _] = strata_shell::night_light::gains(4000);
                for pixel in presenter.expected.as_mut().unwrap().chunks_exact_mut(4) {
                    pixel[0] = (f32::from(pixel[0]) * blue).round() as u8;
                    pixel[1] = (f32::from(pixel[1]) * green).round() as u8;
                }
                presenter.submit_lock(&[Region::from_size(size)], Some(color))?;
            } else {
                presenter.submit(&[damage], None)?;
            }
            if presenter.foreground.is_some() {
                return Err("foreground survived a non-sprite submission".into());
            }
            continue;
        }
        let expected = presenter.expected.as_mut().unwrap();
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
        // Apply brightness after blending the foreground. The readback
        // includes pixels outside the dirty rectangle on every reuse.
        let color = (i < 6).then(|| super::OutputColor::new(80, None));
        if color.is_some() {
            dim_reference(expected);
        }
        // Only report sprite movement. A change in output adjustment must
        // invalidate the rest of the image independently of scene damage.
        presenter.submit_sprites(&[damage], color)?;
    }
    // The final lock readback already contains the white-point pass.
    // Apply the second operation to that reference, then exercise aged
    // swapchain images with both operations enabled on the original stage.
    let combined = super::OutputColor::new(80, Some(4000));
    dim_reference(presenter.expected.as_mut().unwrap());
    presenter.submit(&[damage], Some(combined))?;
    let aged = presenter.partial_checks;
    for _ in 0..8 {
        presenter.submit(&[damage], Some(combined))?;
    }
    if presenter.partial_checks == aged {
        return Err("missing partial display adjustment".into());
    }
    presenter.expected.as_mut().unwrap().copy_from_slice(&base);
    for _ in 0..4 {
        presenter.submit(&[damage], None)?;
    }
    eprintln!("Verified combined Night Light and brightness on aged images and neutral reset");
    let partial = aged - before;
    if partial == 0 || reused != 6 {
        return Err("missing partial repair or retained foreground".into());
    }
    eprintln!(
        "Verified 12 foreground frames ({reused} placement-only moves, {partial} partial repairs, {glyph_bytes} glyph bytes, brightness, plain removal and confirmed Night Light lock)"
    );
    Ok(())
}

fn dim_reference(expected: &mut [u8]) {
    for pixel in expected.chunks_exact_mut(4) {
        for channel in pixel.iter_mut() {
            *channel = ((u16::from(*channel) * 4 + 2) / 5) as u8;
        }
        pixel[3] += 51;
    }
}
