//! Ordered, nearest-sampled batches of the shell's retained RGBA pages.
//! Keep a batch alive until its slot's completion fence. A later batch can
//! borrow the same immutable image but always writes its own placement data.
use super::{
    Error, PhysicalDevice,
    quad::{Pipeline, Sample, TEXTURE_STRIDE},
    texture::Source,
    vk,
};
use crate::shell_ui::sprites::Page;
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryBuffer},
    reexports::ash::Device,
};
use std::rc::Rc;

struct Resident {
    source: Source,
    pixels: MemoryBuffer,
}

struct Draw {
    resident: Rc<Resident>,
    upload: Option<u64>,
    instances: u64,
    count: u32,
}

#[derive(Default)]
pub(super) struct Batch {
    draws: Vec<Draw>,
    pub uploaded: usize,
    pub end: usize,
}

fn reserve<'a>(
    bytes: &'a mut [u8],
    cursor: &mut usize,
    size: usize,
) -> Result<&'a mut [u8], Error> {
    let end = cursor.checked_add(size).ok_or("atlas upload overflow")?;
    let slice = bytes
        .get_mut(*cursor..end)
        .ok_or("insufficient atlas staging space")?;
    *cursor = end;
    Ok(slice)
}

pub(super) fn capacity<'a>(pages: impl IntoIterator<Item = &'a Page>) -> Result<usize, Error> {
    let mut total = 0usize;
    for page in pages {
        total = page
            .placements()
            .len()
            .checked_mul(TEXTURE_STRIDE)
            .and_then(|bytes| bytes.checked_add(page.pixels().len()))
            .and_then(|bytes| bytes.checked_add(total))
            .ok_or("atlas capacity overflow")?;
    }
    Ok(total)
}

impl Batch {
    /// Previous must describe images already submitted on this same graphics
    /// queue. Keeping their CPU allocation alive makes identity comparison
    /// safe even as the shell replaces an old page with another of equal size.
    pub fn stage<'a>(
        &self,
        gpu: &PhysicalDevice,
        device: &Device,
        extent: vk::Extent2D,
        pages: impl IntoIterator<Item = &'a Page>,
        alpha: u8,
        storage: &mut [u8],
        mut cursor: usize,
    ) -> Result<Self, Error> {
        if !cursor.is_multiple_of(4) {
            return Err("unaligned atlas allocation".into());
        }
        let mut next = Self::default();
        for page in pages {
            let pixels = page.pixels();
            let size = pixels.size();
            if pixels.format() != Fourcc::Abgr8888
                || size.w <= 0
                || size.h <= 0
                || size.w.checked_mul(4) != Some(pixels.stride())
                || (pixels.stride() as usize).checked_mul(size.h as usize) != Some(pixels.len())
            {
                return Err("expected tightly packed premultiplied RGBA atlas".into());
            }
            let existing = self.draws.iter().find(|d| {
                d.resident.pixels.size() == size && d.resident.pixels.as_ptr() == pixels.as_ptr()
            });
            let (resident, upload) = if let Some(previous) = existing {
                (previous.resident.clone(), None)
            } else {
                let offset = cursor as u64;
                reserve(storage, &mut cursor, pixels.len())?.copy_from_slice(&pixels);
                let source = Source::rgba(
                    gpu,
                    device,
                    vk::Extent2D {
                        width: size.w as u32,
                        height: size.h as u32,
                    },
                )?;
                next.uploaded += pixels.len();
                (Rc::new(Resident { source, pixels }), Some(offset))
            };
            let instances = cursor as u64;
            let count = u32::try_from(page.placements().len())?;
            for region in page.placements() {
                let dest = region.destination;
                let (x, y) = (region.source.x, region.source.y);
                let (w, h) = (dest.size.w, dest.size.h);
                if w <= 0 || h <= 0 || x < 0 || y < 0 || x > size.w - w || y > size.h - h {
                    return Err("atlas region outside source".into());
                }
                let sample = Sample {
                    bounds: vk::Rect2D {
                        offset: vk::Offset2D {
                            x: dest.loc.x,
                            y: dest.loc.y,
                        },
                        extent: vk::Extent2D {
                            width: w as u32,
                            height: h as u32,
                        },
                    },
                    origin: [x as f32 / size.w as f32, y as f32 / size.h as f32],
                    dx: [w as f32 / size.w as f32, 0.],
                    dy: [0., h as f32 / size.h as f32],
                    opacity: f32::from(alpha) * f32::from(page.opacity) / (255. * 255.),
                };
                sample.pack(reserve(storage, &mut cursor, TEXTURE_STRIDE)?, extent);
            }
            next.draws.push(Draw {
                resident,
                upload,
                instances,
                count,
            });
        }
        next.end = cursor;
        Ok(next)
    }

    pub fn prepare(&self, cmd: vk::CommandBuffer, staging: vk::Buffer) {
        for draw in &self.draws {
            if let Some(offset) = draw.upload {
                draw.resident.source.prepare_at(cmd, staging, offset, None);
            }
        }
    }

    pub fn draw(
        &self,
        pipeline: &Pipeline,
        cmd: vk::CommandBuffer,
        extent: vk::Extent2D,
        clip: vk::Rect2D,
        staging: vk::Buffer,
    ) {
        for draw in &self.draws {
            pipeline.bind_source(cmd, draw.resident.source.set);
            pipeline.draw(cmd, extent, clip, staging, draw.instances, draw.count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_overflow_keeps_the_cursor_and_previous_records_intact() {
        let mut bytes = [7; 24];
        let mut cursor = 12;
        for len in [13, usize::MAX] {
            assert!(reserve(&mut bytes, &mut cursor, len).is_err());
            assert_eq!(cursor, 12);
            assert_eq!(bytes, [7; 24]);
        }
        reserve(&mut bytes, &mut cursor, 12).unwrap().fill(9);
        assert_eq!(cursor, 24);
        assert_eq!(&bytes[..12], &[7; 12]);
        assert_eq!(&bytes[12..], &[9; 12]);
    }
}
