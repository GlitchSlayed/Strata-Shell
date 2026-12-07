//! Premultiplied glyph images shared by immutable shell sprite snapshots.
use crate::shell_ui::sprites::Image;
use cosmic_text::{CacheKey, FontSystem, SwashCache, SwashContent};
use std::collections::HashMap;

// Bound tinted copies independently of cosmic-text's metrics and glyph mask cache.
const BYTE_LIMIT: usize = 256 * 1024;
const ENTRY_LIMIT: usize = 256;

pub(super) struct Ink {
    pub image: Image,
    pub offset: (i32, i32),
    pub size: (i32, i32),
}

#[derive(Default)]
pub(super) struct GlyphImages {
    entries: HashMap<(CacheKey, [u8; 4]), Option<Ink>>,
    bytes: usize,
}

impl GlyphImages {
    /// None represents a blank glyph. An oversized glyph needs the raster path.
    pub fn get(
        &mut self,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        key: CacheKey,
        color: [u8; 4],
    ) -> Result<Option<&Ink>, ()> {
        let id = (key, color);
        if !self.entries.contains_key(&id) {
            let mut bytes = 0;
            let mut ink = None;
            if let Some(glyph) = swash.get_image(fonts, key) {
                let p = glyph.placement;
                if p.width != 0 && p.height != 0 && glyph.content != SwashContent::SubpixelMask {
                    let count = u64::from(p.width) * u64::from(p.height);
                    if count > (BYTE_LIMIT / 4) as u64 {
                        return Err(());
                    }
                    bytes = count as usize * 4;
                    let mut rgba = Vec::with_capacity(bytes);
                    let mut append = |r, g, b, coverage: u8| {
                        let a = (u32::from(coverage) * u32::from(color[3]) + 127) / 255;
                        rgba.extend([r, g, b].map(|v: u8| ((u32::from(v) * a + 127) / 255) as u8));
                        rgba.push(a as u8);
                    };
                    match glyph.content {
                        SwashContent::Mask => {
                            for &coverage in &glyph.data {
                                append(color[0], color[1], color[2], coverage);
                            }
                        }
                        SwashContent::Color => {
                            for pixel in glyph.data.chunks_exact(4) {
                                append(pixel[0], pixel[1], pixel[2], pixel[3]);
                            }
                        }
                        SwashContent::SubpixelMask => unreachable!(),
                    }
                    let size = (p.width as i32, p.height as i32);
                    ink = Some(Ink {
                        image: Image::rgba(rgba, size),
                        offset: (p.left, -p.top),
                        size,
                    });
                }
            }
            if self.entries.len() == ENTRY_LIMIT || self.bytes + bytes > BYTE_LIMIT {
                self.entries.clear();
                self.bytes = 0;
            }
            self.entries.insert(id, ink);
            self.bytes += bytes;
        }
        Ok(self.entries[&id].as_ref())
    }
}
