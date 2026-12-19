//! Additional sprite scenes, with no external client data or desktop capture.
use super::{SIZE, controls::SCALES, pattern};
use crate::{
    output_scale::{Raster, px},
    shell_ui::sprites::{Image, Page, Sprite, SpriteBatch},
    typography::Typography,
    vulkan::{Error, atlas},
};
use std::sync::Arc;

pub(super) struct Frame {
    pub pages: Arc<[Page]>,
    pub pixels: Vec<([u8; 4], u8)>,
    pub moved: bool,
}

fn patch(scale: f64, alternate: bool) -> Image {
    let (w, h) = (px(8, scale), px(9, scale));
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let alpha = if (x + y) % 3 == 0 { 111 } else { 255 };
            let r = (x * 109 / w) as u8;
            let b = (y * 97 / h) as u8;
            rgba.extend(if alternate {
                [b, 87, r, alpha]
            } else {
                [r, 27, b, alpha]
            });
        }
    }
    Image::rgba(rgba, (w, h))
}

fn reference(sprites: &[Sprite], seed: u8) -> Vec<([u8; 4], u8)> {
    let (w, h) = (SIZE.width as usize, SIZE.height as usize);
    // Paint each unpacked sprite on transparent black to get its original
    // premultiplied texels. Raster::blend_rgba floors the destination term
    // on a nonempty background. UNORM blending may vary by one code only
    // where a nonzero, non-opaque source actually contributed.
    let mut layer = Raster::new((w as i32, h as i32), 1.);
    let mut expected: Vec<_> = (0..w * h)
        .map(|i| (pattern(i % w, i / w, seed), 0))
        .collect();
    for sprite in sprites {
        layer.fill(0);
        sprite.paint(&mut layer);
        for y in 9..h {
            for x in 13..w {
                let i = (y * w + x) * 4;
                let source = [layer[i + 2], layer[i + 1], layer[i], layer[i + 3]];
                if source[3] == 0 {
                    continue;
                }
                let (pixel, tolerance) = &mut expected[y * w + x];
                *tolerance = u8::from(source[3] != 255);
                let inverse = 255 - u32::from(source[3]);
                for (dest, src) in pixel.iter_mut().zip(source) {
                    *dest = src.saturating_add(((u32::from(*dest) * inverse + 127) / 255) as u8);
                }
            }
        }
    }
    expected
}

pub(super) fn frames(glyphs: bool) -> Result<Vec<Frame>, Error> {
    let mut text = glyphs.then(Typography::default);
    let mut output = Vec::new();
    for scale in SCALES {
        let target = Raster::new((72, 48), scale);
        let mut batch = SpriteBatch::default();
        let mut icon = patch(scale, false);
        // Keep the rule on its own page to exercise ordered page changes.
        let mut rule = Image::rgba([3, 108, 171, 186].repeat(512), (512, 1));
        for (dx, change) in [(0, false), (4, false), (4, true)] {
            if change {
                icon = patch(scale, true);
                rule = Image::rgba([91, 17, 101, 143].repeat(512), (512, 1));
            }
            let x = |n| px(n + dx, scale);
            let mut sprites = vec![
                Sprite::at(&rule, (-7, px(13, scale))),
                Sprite::at(&icon, (x(7), px(9, scale))),
                Sprite::at(&icon, (x(29), px(19, scale))),
            ];
            if let Some(text) = &mut text {
                let color = if change {
                    [211, 93, 141, 167]
                } else {
                    [241, 232, 207, 239]
                };
                let count = sprites.len();
                if !text.caption_sprites(
                    &target,
                    (0, 0, 72, 48),
                    (24 + dx, 6),
                    "AAA",
                    10.,
                    color,
                    &mut sprites,
                ) || count == sprites.len()
                {
                    return Err("the glyph probe needs a usable sans-serif font".into());
                }
            }
            let seed = (output.len() as u8).wrapping_mul(67);
            // Fade only the rule on the residency-preserving move. Use a
            // separately premultiplied reference, exact in all four channels.
            let moved = dx != 0 && !change;
            let original = moved.then(|| {
                let faded = Image::rgba([1, 36, 57, 62].repeat(512), (512, 1));
                std::mem::replace(&mut sprites[0], Sprite::at(&faded, (-7, px(13, scale))))
            });
            let pixels = reference(&sprites, seed);
            if let Some(rule) = original {
                sprites[0] = rule;
            }
            batch.replace(sprites);
            let mut pages = batch.pages();
            if moved {
                Arc::make_mut(&mut pages)[0].opacity = 85;
            }
            if pages.len() < 2
                || !pixels.iter().enumerate().any(|(i, &(c, _))| {
                    c != pattern(i % SIZE.width as usize, i / SIZE.width as usize, seed)
                })
            {
                return Err("atlas fixture did not exercise visible, ordered pages".into());
            }
            output.push(Frame {
                pages,
                pixels,
                moved,
            });
        }
    }
    Ok(output)
}

pub(super) fn capacity(frames: &[Frame]) -> Result<usize, Error> {
    frames
        .iter()
        .try_fold(0, |max, f| Ok(max.max(atlas::capacity(f.pages.iter())?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vulkan::{Instance, PhysicalDevice, Probe, Version, offscreen, with_device};

    #[test]
    #[ignore = "requires Vulkan 1.3 and a sans-serif font"]
    fn glyph_and_icon_pages_match_independent_raster_drawing() -> Result<(), Error> {
        let instance = Instance::new(Version::VERSION_1_3, None)?;
        let gpu = PhysicalDevice::enumerate(&instance)?
            .next()
            .ok_or("missing Vulkan device")?;
        with_device(&gpu, None, Probe::Composition, |device, family| {
            offscreen::verify_atlas(&gpu, device, family, true)
        })
    }
}
