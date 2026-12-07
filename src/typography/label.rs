//! Retain positioned glyphs between shell repaints. The shared Swash cache owns the bitmaps.
use super::{Align, InterfaceFace, TextStyle};
use crate::output_scale::Raster;
use cosmic_text::{Buffer, CacheKey, Color, FontSystem, Metrics, Shaping, SwashCache};
use std::{
    borrow::Cow,
    cell::OnceCell,
    hash::{DefaultHasher, Hash, Hasher},
};

pub(super) const MAX_LABEL_BYTES: usize = 128;
const SLOTS: usize = 256;
const WAYS: usize = 4;

#[derive(Clone)]
struct Glyph {
    key: CacheKey,
    x: i32,
    y: i32,
    color: Option<Color>,
}

#[derive(Clone)]
pub(super) struct Label {
    glyphs: Box<[Glyph]>,
    advance: f32,
    ink_center: OnceCell<Option<(i32, i32)>>,
}

impl Label {
    fn shape(
        fonts: &mut FontSystem,
        face: &InterfaceFace,
        text: &str,
        size: f32,
        width: i32,
        style: TextStyle,
    ) -> Self {
        let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.35));
        buffer.set_size(fonts, Some(width.max(1) as f32), None);
        buffer.set_text(fonts, text, &face.attrs(style), Shaping::Advanced);
        // Default RTL lines are anchored at the far edge of the screen-wide buffer.
        if buffer.layout_runs().any(|run| run.rtl) {
            for line in &mut buffer.lines {
                line.set_align(Some(cosmic_text::Align::Left));
            }
        }
        buffer.shape_until_scroll(fonts, false);
        let mut advance = 0f32;
        let mut glyphs = Vec::new();
        for run in buffer.layout_runs() {
            advance = advance.max(run.line_w);
            for glyph in run.glyphs {
                let placed = glyph.physical((0., 0.), 1.);
                glyphs.push(Glyph {
                    key: placed.cache_key,
                    x: placed.x,
                    y: run.line_y as i32 + placed.y,
                    color: glyph.color_opt,
                });
            }
        }
        Self {
            glyphs: glyphs.into_boxed_slice(),
            advance,
            ink_center: OnceCell::new(),
        }
    }

    fn pixels(
        &self,
        fonts: &mut FontSystem,
        cache: &mut SwashCache,
        color: Color,
        mut visit: impl FnMut(i32, i32, Color),
    ) {
        for glyph in &self.glyphs {
            cache.with_pixels(fonts, glyph.key, glyph.color.unwrap_or(color), |x, y, c| {
                if c.a() != 0 {
                    visit(glyph.x + x, glyph.y + y, c);
                }
            });
        }
    }

    pub(super) fn centered_sprites(
        &self,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        images: &mut super::glyph_images::GlyphImages,
        (x, y): (i32, i32),
        (left, top, width, height): (i32, i32, i32, i32),
        color: [u8; 4],
        sprites: &mut Vec<crate::shell_ui::sprites::Sprite>,
    ) -> bool {
        // Title width alone does not bound the number of combining glyphs.
        if self.glyphs.len() > 256 {
            return false;
        }
        let start = sprites.len();
        let x = x - (self.advance * 0.5).round() as i32;
        for glyph in &self.glyphs {
            let tint = glyph.color.map_or(color, |c| [c.r(), c.g(), c.b(), color[3]]);
            let Ok(ink) = images.get(fonts, swash, glyph.key, tint) else {
                sprites.truncate(start);
                return false;
            };
            let Some(ink) = ink else { continue };
            let gx = x + glyph.x + ink.offset.0;
            let gy = y + glyph.y + ink.offset.1;
            if gx < left || gy < top || gx + ink.size.0 > left + width || gy + ink.size.1 > top + height {
                sprites.truncate(start);
                return false;
            }
            sprites.push(crate::shell_ui::sprites::Sprite::at(&ink.image, (gx, gy)));
        }
        true
    }

    pub(super) fn draw(
        &self,
        fonts: &mut FontSystem,
        cache: &mut SwashCache,
        pixels: &mut Raster,
        (mut x, mut y): (i32, i32),
        color: [u8; 4],
        align: Align,
    ) {
        match align {
            Align::Left => {}
            Align::Center => x -= (self.advance * 0.5).round() as i32,
            Align::Right => x -= self.advance.round() as i32,
            Align::InkCenter => {
                let Some((dx, dy)) = self.ink_center.get_or_init(|| {
                    let (mut l, mut t, mut r, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                    self.pixels(fonts, cache, Color::rgb(255, 255, 255), |gx, gy, c| {
                        if c.a() >= 32 {
                            l = l.min(gx);
                            t = t.min(gy);
                            r = r.max(gx + 1);
                            b = b.max(gy + 1);
                        }
                    });
                    (l != i32::MAX).then(|| ((l + r) / 2, (t + b) / 2))
                }) else {
                    return;
                };
                x -= dx;
                y -= dy;
            }
        }
        let (width, height) = pixels.size;
        self.pixels(
            fonts,
            cache,
            Color::rgb(color[0], color[1], color[2]),
            |dx, dy, c| {
                let (xx, yy) = (x + dx, y + dy);
                if xx < 0 || yy < 0 || xx >= width || yy >= height {
                    return;
                }
                let i = (yy as usize * width as usize + xx as usize) * 4;
                let dest = &mut pixels[i..i + 4];
                let [r, g, b, coverage] = c.as_rgba();
                let alpha = (u32::from(coverage) * u32::from(color[3]) + 127) / 255;
                let remaining = 255 - alpha;
                for (out, fg) in dest.iter_mut().zip([r, g, b]) {
                    *out = ((u32::from(fg) * alpha + u32::from(*out) * remaining) / 255) as u8;
                }
                dest[3] = (alpha + u32::from(dest[3]) * remaining / 255) as u8;
            },
        );
    }
}

struct Entry {
    text: Box<str>,
    size: u32,
    width: i32,
    style: TextStyle,
    label: Label,
}

#[derive(Default)]
pub(super) struct LabelCache {
    slots: Vec<Option<Entry>>,
}

impl LabelCache {
    pub(super) fn clear(&mut self) {
        self.slots.clear();
    }

    pub(super) fn layout(
        &mut self,
        fonts: &mut FontSystem,
        face: &InterfaceFace,
        text: &str,
        size: f32,
        width: i32,
        style: TextStyle,
    ) -> Cow<'_, Label> {
        let mut shape = || Label::shape(fonts, face, text, size, width, style);
        if text.len() > MAX_LABEL_BYTES {
            return Cow::Owned(shape());
        }
        let bits = size.to_bits();
        let mut hash = DefaultHasher::new();
        (text, bits, width, style).hash(&mut hash);
        if self.slots.is_empty() {
            self.slots.resize_with(SLOTS, || None);
        }
        let start = (hash.finish() as usize % (SLOTS / WAYS)) * WAYS;
        let set = &mut self.slots[start..start + WAYS];
        let found = set.iter().position(|slot| {
            slot.as_ref().is_some_and(|entry| {
                entry.size == bits
                    && entry.width == width
                    && entry.style == style
                    && entry.text.as_ref() == text
            })
        });
        let index = found.unwrap_or_else(|| {
            // FIFO within this set keeps independent, frequently repainted labels from
            // continually evicting one another. Hits require no movement or allocation.
            set.rotate_right(1);
            set[0] = Some(Entry {
                text: text.into(),
                size: bits,
                width,
                style,
                label: shape(),
            });
            0
        });
        Cow::Borrowed(&set[index].as_ref().unwrap().label)
    }
}

#[cfg(test)]
impl LabelCache {
    pub(super) fn retained_bytes(&self) -> usize {
        self.slots.capacity() * size_of::<Option<Entry>>()
            + self
                .slots
                .iter()
                .flatten()
                .map(|e| e.text.len() + size_of_val(&*e.label.glyphs))
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cycling_titles_replaces_slots_and_long_labels_are_transient() {
        let mut text = crate::typography::Typography::default();
        for id in 0..(2 * SLOTS) {
            text.labels.layout(
                &mut text.fonts,
                &text.face,
                &format!("Title {id}"),
                14.,
                100,
                400.into(),
            );
        }
        let occupied = text.labels.slots.iter().flatten().count();
        assert!((1..=SLOTS).contains(&occupied));
        let bytes = text.labels.retained_bytes();
        let long = "x".repeat(MAX_LABEL_BYTES + 1);
        assert!(matches!(
            text.labels
                .layout(&mut text.fonts, &text.face, &long, 14., 100, 400.into()),
            Cow::Owned(_)
        ));
        assert_eq!(text.labels.retained_bytes(), bytes);
        text.labels.clear();
        assert!(text.labels.slots.is_empty());
    }
}
