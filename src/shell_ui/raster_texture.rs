//! Upload immutable, premultiplied RGBA shell rasters to a retained GLES texture.
use crate::output_damage::DamageSet;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ContextId, ImportMem, Renderer, Texture,
            element::memory::{MemoryBuffer, MemoryRenderBuffer},
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture},
        },
    },
    utils::{Physical, Rectangle, Transform},
};

struct Uploaded {
    pixels: MemoryBuffer,
    context: ContextId<GlesTexture>,
    texture: GlesTexture,
}

/// One retained image per shell layer. Snapshots and prepared textures can outlive a repaint.
#[derive(Default)]
pub struct RasterTexture {
    last: Option<Uploaded>,
}

/// Successful GLES transfers for one shell raster in this frame.
#[derive(Clone, Copy, Default)]
pub struct Upload {
    pub calls: usize,
    pub bytes: usize,
}

pub struct PreparedRaster {
    pub texture: GlesTexture,
    /// Output-local pixel damage relative to the preceding compatible raster.
    pub damage: Option<DamageSet>,
    pub upload: Upload,
}

impl PreparedRaster {
    /// Shell layers start at the output origin and store premultiplied device pixels.
    pub fn draw(&self, frame: &mut GlesFrame<'_, '_>, damage: &[Rectangle<i32, Physical>]) -> Result<(), GlesError> {
        let size = self.texture.size();
        frame.render_texture_from_to(&self.texture, Rectangle::from_size(size.to_f64()),
            Rectangle::from_size((size.w, size.h).into()), damage, &[], Transform::Normal, 1., None, &[])
    }
}

impl RasterTexture {
    /// Resolve another immutable snapshot sampled during the same composition.
    pub fn source(
        &self,
        gpu: &mut GlesRenderer,
        snapshot: &MemoryRenderBuffer,
    ) -> Result<GlesTexture, GlesError> {
        let pixels = snapshot.memory();
        if let Some(last) = &self.last
            && last.context == gpu.context_id()
            && last.pixels.size() == pixels.size()
            && last.pixels.format() == pixels.format()
            && last.pixels.as_ptr() == pixels.as_ptr()
        {
            return Ok(last.texture.clone());
        }
        snapshot.import_texture(gpu)
    }

    pub fn prepare(
        &mut self,
        gpu: &mut GlesRenderer,
        snapshot: &MemoryRenderBuffer,
    ) -> Result<PreparedRaster, GlesError> {
        let pixels = snapshot.memory();
        let mut upload = Upload::default();
        if pixels.format() != Fourcc::Abgr8888 || pixels.size().is_empty() {
            self.last = None;
            return Ok(PreparedRaster {
                texture: snapshot.import_texture(gpu)?,
                damage: None,
                upload,
            });
        }
        let byte_len = pixels.stride() as usize * pixels.size().h as usize;
        let context = gpu.context_id();
        let mut full_import_damage = None;
        if let Some(last) = &mut self.last
            && last.context == context
            && last.pixels.size().w == pixels.size().w
        {
            let same_size = last.pixels.size() == pixels.size();
            if same_size && last.pixels.as_ptr() == pixels.as_ptr() {
                return Ok(PreparedRaster {
                    texture: last.texture.clone(),
                    damage: Some(DamageSet::default()),
                    upload,
                });
            }
            let changes = dirty_rows(
                &last.pixels[..last.pixels.stride() as usize * last.pixels.size().h as usize],
                &pixels[..byte_len],
                pixels.size().w as usize,
            );
            if same_size && changes.as_slice().is_empty() {
                last.pixels = pixels;
                return Ok(PreparedRaster {
                    texture: last.texture.clone(),
                    damage: Some(DamageSet::default()),
                    upload,
                });
            }
            // A caller holding an older prepared handle can still draw it. A
            // unique texture can be updated after its outstanding GPU read fence.
            if same_size && last.texture.is_unique_reference() {
                let result = changes.as_slice().iter().try_for_each(|r| {
                    gpu.update_memory(
                        &last.texture,
                        &pixels,
                        Rectangle::new((r.loc.x, r.loc.y).into(), (r.size.w, r.size.h).into()),
                    )?;
                    upload.calls += 1;
                    upload.bytes += r.size.w as usize * r.size.h as usize * 4;
                    Ok::<_, GlesError>(())
                });
                if result.is_ok() {
                    last.pixels = pixels;
                    return Ok(PreparedRaster {
                        texture: last.texture.clone(),
                        damage: Some(changes),
                        upload,
                    });
                }
            }
            full_import_damage = Some(changes);
        }
        // A failed sub-upload may have changed a prefix of the regions. Discard
        // its texture before a full import, even if the full import also fails.
        self.last = None;
        let texture = gpu.import_memory(&pixels, pixels.format(), pixels.size(), false)?;
        upload.calls += 1;
        upload.bytes += byte_len;
        self.last = Some(Uploaded {
            context,
            pixels,
            texture: texture.clone(),
        });
        Ok(PreparedRaster {
            texture,
            damage: full_import_damage,
            upload,
        })
    }
}

const BLOCK: usize = 16;

/// A wide strip can contain two unrelated changes on either side of a large
/// clean gap. Keep a single upload for small changes and dense raster updates.
fn add_strip(
    damage: &mut DamageSet,
    run: Rectangle<i32, Physical>,
    before: &[u8],
    after: &[u8],
    stride: usize,
) {
    let width = run.size.w as usize;
    let height = run.size.h as usize;
    if width < 8 * BLOCK || width * height < 32 * 1024 {
        damage.add(run);
        return;
    }

    // Intersect the clean intervals containing the midpoint of every row.
    // Once either side has changed, later rows need only check the remaining gap.
    let row_bytes = width * 4;
    let middle = width / (2 * BLOCK) * BLOCK * 4;
    let mut left = 0;
    let mut right = row_bytes;
    let offset = run.loc.y as usize * stride + run.loc.x as usize * 4;
    for row in 0..height {
        let start = offset + row * stride;
        let a = &before[start..start + row_bytes];
        let b = &after[start..start + row_bytes];
        if a[left..right] == b[left..right] {
            continue;
        }
        if let Some(block) = a[left..middle]
            .chunks_exact(BLOCK * 4)
            .zip(b[left..middle].chunks_exact(BLOCK * 4))
            .rposition(|(a, b)| a != b)
        {
            left += (block + 1) * BLOCK * 4;
        }
        if let Some(block) = a[middle..right]
            .chunks(BLOCK * 4)
            .zip(b[middle..right].chunks(BLOCK * 4))
            .position(|(a, b)| a != b)
        {
            right = middle + block * BLOCK * 4;
        }
        // Save at least half the transfer before issuing another GLES call.
        if right - left < row_bytes / 2 {
            damage.add(run);
            return;
        }
    }
    let left_width = (left / 4) as i32;
    let right_offset = (right / 4) as i32;
    damage.add(Rectangle::new(run.loc, (left_width, run.size.h).into()));
    damage.add(Rectangle::new(
        (run.loc.x + right_offset, run.loc.y).into(),
        (run.size.w - right_offset, run.size.h).into(),
    ));
}

// Compare whole groups first. Only changed rows pay for locating horizontal
// bounds, in 16-texel blocks. Separated scanline runs stay separate.
fn dirty_rows(previous: &[u8], next: &[u8], width: usize) -> DamageSet {
    let stride = width * 4;
    let group_bytes = stride * BLOCK;
    let mut damage = DamageSet::default();
    let mut run: Option<Rectangle<i32, Physical>> = None;
    for (group, (a, b)) in previous
        .chunks(group_bytes)
        .zip(next.chunks(group_bytes))
        .enumerate()
    {
        if a == b {
            continue;
        }
        for (row, (before, after)) in a
            .chunks_exact(stride)
            .zip(b.chunks_exact(stride))
            .enumerate()
        {
            if before == after {
                continue;
            }
            let mut blocks = before
                .chunks(BLOCK * 4)
                .zip(after.chunks(BLOCK * 4))
                .enumerate();
            let (first, _) = blocks.find(|(_, (a, b))| a != b).unwrap();
            let last = blocks.rfind(|(_, (a, b))| a != b).map_or(first, |(i, _)| i);
            let x = first * BLOCK;
            let y = (group * BLOCK + row) as i32;
            let right = ((last + 1) * BLOCK).min(width);
            let rect = Rectangle::new((x as i32, y).into(), ((right - x) as i32, 1).into());
            run = Some(match run.take() {
                Some(old) if old.loc.y + old.size.h == y => old.merge(rect),
                Some(old) => {
                    add_strip(&mut damage, old, previous, next, stride);
                    rect
                }
                None => rect,
            });
        }
    }
    if let Some(run) = run {
        add_strip(&mut damage, run, previous, next, stride);
    }

    // A shell raster starts at the output origin. Missing rows on the shorter
    // side are transparent. Include every nonzero block that appears or disappears.
    let common = previous.len().min(next.len());
    let longer = if previous.len() > common {
        previous
    } else {
        next
    };
    let zero = [0; BLOCK * 4];
    let tail = &longer[common..];
    let mut bounds: Option<Rectangle<i32, Physical>> = None;
    for (row, pixels) in tail.chunks_exact(stride).enumerate() {
        let mut occupied = pixels
            .chunks(BLOCK * 4)
            .enumerate()
            .filter(|(_, block)| *block != &zero[..block.len()]);
        if let Some((first, _)) = occupied.next() {
            let last = occupied.next_back().map_or(first, |(index, _)| index);
            let x = first * BLOCK;
            let right = ((last + 1) * BLOCK).min(width);
            let area = Rectangle::new(
                (x as i32, (common / stride + row) as i32).into(),
                ((right - x) as i32, 1).into(),
            );
            bounds = Some(bounds.map_or(area, |current| current.merge(area)));
        }
    }
    if let Some(bounds) = bounds {
        damage.add(bounds);
    }
    damage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_changes_compare_the_common_rows_and_include_visible_tail_pixels() {
        let width = 37;
        let short = vec![0; width * 13 * 4];
        let mut tall = vec![0; width * 30 * 4];
        assert!(dirty_rows(&short, &tall, width).as_slice().is_empty());
        for (x, y) in [(1, 11), (35, 13), (36, 29)] {
            tall[(y * width + x) * 4 + 3] = 255;
        }
        for delta in [
            dirty_rows(&short, &tall, width),
            dirty_rows(&tall, &short, width),
        ] {
            assert_eq!(
                delta.as_slice(),
                &[
                    Rectangle::new((0, 11).into(), (16, 1).into()),
                    Rectangle::new((32, 13).into(), (5, 17).into()),
                ]
            );
        }
    }

    #[test]
    fn a_wide_run_skips_only_blocks_clean_on_every_row() {
        let (width, height) = (379, 134);
        let old = vec![0; width * height * 4];
        let mut new = old.clone();
        // The strip starts away from the origin and ends in a partial block.
        for y in 3..131 {
            let x = if y % 2 == 0 { 49 } else { width - 1 };
            new[(y * width + x) * 4] = 1;
        }
        new[(29 * width + 82) * 4 + 3] = 1;
        new[(37 * width + 354) * 4 + 2] = 1;
        let expected = [
            Rectangle::new((48, 3).into(), (48, 128).into()),
            Rectangle::new((352, 3).into(), (27, 128).into()),
        ];
        assert_eq!(dirty_rows(&old, &new, width).as_slice(), &expected);
        assert_eq!(dirty_rows(&new, &old, width).as_slice(), &expected);

        // Even a single changed component at the midpoint can invalidate the gap.
        new[(92 * width + 209) * 4 + 1] = 1;
        assert_eq!(
            dirty_rows(&old, &new, width).as_slice(),
            &[Rectangle::new((48, 3).into(), (331, 128).into())]
        );
    }

    #[test]
    fn sparse_equal_height_strips_and_changed_tail_survive_a_resize() {
        let width = 320;
        let old = vec![0; width * 211 * 4];
        let mut new = vec![0; width * 214 * 4];
        for y in (0..105).chain(106..211) {
            for x in [7, 313] {
                new[(y * width + x) * 4] = 8;
            }
        }
        new[(213 * width + 160) * 4] = 8;
        let expected = [
            Rectangle::new((0, 0).into(), (16, 105).into()),
            Rectangle::new((304, 0).into(), (16, 105).into()),
            Rectangle::new((0, 106).into(), (16, 105).into()),
            Rectangle::new((304, 106).into(), (16, 105).into()),
            Rectangle::new((160, 213).into(), (16, 1).into()),
        ];
        assert_eq!(dirty_rows(&old, &new, width).as_slice(), &expected);
        assert_eq!(dirty_rows(&new, &old, width).as_slice(), &expected);
    }

    #[test]
    fn covers_every_changed_texel_across_groups_and_partial_blocks() {
        let (width, height) = (37, 177);
        let original = vec![0; width * height * 4];
        let mut next = original.clone();
        assert!(dirty_rows(&original, &next, width).as_slice().is_empty());
        for (x, y) in [(36, 0), (0, 15), (18, 16), (33, 176)] {
            next[(y * width + x) * 4 + 3] = 255;
        }
        let changed = dirty_rows(&original, &next, width);
        assert_eq!(
            changed.as_slice(),
            &[
                Rectangle::new((32, 0).into(), (5, 1).into()),
                Rectangle::new((0, 15).into(), (32, 2).into()),
                Rectangle::new((32, 176).into(), (5, 1).into()),
            ]
        );
        for y in (2..height).step_by(4) {
            next[(y * width + y % width) * 4] = 11;
        }
        let changed = dirty_rows(&original, &next, width);
        let mut repaired = original.clone();
        for r in changed.as_slice() {
            for y in r.loc.y..r.loc.y + r.size.h {
                let start = (y as usize * width + r.loc.x as usize) * 4;
                let end = start + r.size.w as usize * 4;
                repaired[start..end].copy_from_slice(&next[start..end]);
            }
        }
        assert_eq!(repaired, next);
    }
}

#[cfg(test)]
mod gles_tests {
    use super::*;
    use smithay::backend::{
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::ExportMem,
    };
    use smithay::utils::Transform;

    fn snapshot(bytes: &[u8], size: (i32, i32)) -> MemoryRenderBuffer {
        MemoryRenderBuffer::from_slice(bytes, Fourcc::Abgr8888, size, 1, Transform::Normal, None)
    }

    fn check(gpu: &mut GlesRenderer, texture: &GlesTexture, bytes: &[u8], size: (i32, i32)) {
        let rect = Rectangle::from_size(size.into());
        let map = gpu.copy_texture(texture, rect, Fourcc::Abgr8888).unwrap();
        assert_eq!(gpu.map_texture(&map).unwrap(), bytes);
    }

    #[test]
    #[ignore = "requires EGL/GLES with RGBA readback"]
    fn sparse_uploads_keep_held_textures_and_snapshot_pixels_independent() {
        let device = EGLDevice::enumerate().unwrap().next().unwrap();
        let display = unsafe { EGLDisplay::new(device) }.unwrap();
        let context = EGLContext::new(&display).unwrap();
        let mut gpu = unsafe { GlesRenderer::new(context) }.unwrap();
        let mut cache = RasterTexture::default();
        let size = (75, 41);
        let original: Vec<_> = (0..size.0 * size.1)
            .flat_map(|n| [n as u8, (n >> 2) as u8, 91, 255])
            .collect();
        let a = snapshot(&original, size);
        let first = cache.prepare(&mut gpu, &a).unwrap();
        assert_eq!(first.upload.bytes, original.len());
        let id = first.texture.tex_id();
        drop(first);
        let mut changed = original.clone();
        for (x, y) in [(0, 1), (74, 40)] {
            changed[(y * size.0 + x) as usize * 4] ^= 143;
        }
        let b = snapshot(&changed, size);
        let next = cache.prepare(&mut gpu, &b).unwrap();
        assert_eq!(next.texture.tex_id(), id);
        assert_eq!((next.upload.calls, next.upload.bytes), (2, (16 + 11) * 4));
        check(&mut gpu, &next.texture, &changed, size);
        let old = cache.source(&mut gpu, &a).unwrap();
        check(&mut gpu, &old, &original, size);
        let same = cache.prepare(&mut gpu, &snapshot(&changed, size)).unwrap();
        assert_eq!(same.texture.tex_id(), id);
        assert_eq!(same.upload.calls, 0);
        let again = cache.prepare(&mut gpu, &a).unwrap();
        assert_ne!(again.texture.tex_id(), id);
        check(&mut gpu, &next.texture, &changed, size);
        check(&mut gpu, &again.texture, &original, size);
        let tiny = cache
            .prepare(&mut gpu, &snapshot(&[5, 6, 7, 255], (1, 1)))
            .unwrap();
        check(&mut gpu, &tiny.texture, &[5, 6, 7, 255], (1, 1));
        assert!(tiny.damage.is_none());

        let wide_size = (385, 128);
        let blank = vec![0; (wide_size.0 * wide_size.1 * 4) as usize];
        let mut sparse = blank.clone();
        for y in 0..wide_size.1 {
            for x in [32, 384] {
                sparse[((y * wide_size.0 + x) * 4) as usize] = 97;
            }
        }
        drop(
            cache
                .prepare(&mut gpu, &snapshot(&blank, wide_size))
                .unwrap(),
        );
        let split = cache
            .prepare(&mut gpu, &snapshot(&sparse, wide_size))
            .unwrap();
        assert_eq!((split.upload.calls, split.upload.bytes), (2, 17 * 128 * 4));
        check(&mut gpu, &split.texture, &sparse, wide_size);

        // A fixture can reject a real glTexSubImage2D and the ensuing full
        // import. The next preparation must start from known pixel storage.
        if let Some(marker) = std::env::var_os("STRATA_UPLOAD_FAULT_FILE") {
            let marker = std::path::Path::new(&marker);
            drop(split);
            let blank_snapshot = snapshot(&blank, wide_size);
            let sparse_snapshot = snapshot(&sparse, wide_size);
            drop(cache.prepare(&mut gpu, &blank_snapshot).unwrap());
            std::fs::write(marker, "both").unwrap();
            assert!(cache.prepare(&mut gpu, &sparse_snapshot).is_err());
            assert!(cache.last.is_none());
            let recovered = cache.prepare(&mut gpu, &sparse_snapshot).unwrap();
            assert_eq!(recovered.upload.bytes, sparse.len());
            check(&mut gpu, &recovered.texture, &sparse, wide_size);
            assert!(!marker.exists());

            drop(recovered);
            std::fs::write(marker, "sub").unwrap();
            let replaced = cache.prepare(&mut gpu, &blank_snapshot).unwrap();
            assert_eq!(replaced.damage.unwrap().as_slice().len(), 2);
            assert!(replaced.upload.bytes >= blank.len());
            check(&mut gpu, &replaced.texture, &blank, wide_size);
            assert!(!marker.exists());
        }
    }
}
