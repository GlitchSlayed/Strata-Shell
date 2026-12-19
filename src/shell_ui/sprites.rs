//! Retained GLES pages for compositor-owned images painted above live client surfaces.
use crate::output_scale::Raster;
use smithay::{
    backend::renderer::{
        element::memory::MemoryRenderBuffer,
        gles::{AtlasRegion, GlesError, GlesFrame, GlesRenderer, GlesTexture},
    },
    utils::{Physical, Rectangle},
};
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};

type Rect = Rectangle<i32, Physical>;

// Keep heterogeneous images from allocating a mostly empty strip.
const PAGE_EDGE: i32 = 2048;
const MAX_AREA_RATIO: i64 = 4;
const PREVIOUS_PAGE_BYTES: i64 = 512 * 1024;

#[derive(Clone)]
pub struct Image {
    id: u64,
    pixels: Arc<[u8]>,
    size: (i32, i32),
}

impl Image {
    pub fn rgba(pixels: Vec<u8>, size: (i32, i32)) -> Self {
        assert!(size.0 > 0 && size.1 > 0 && pixels.len() == size.0 as usize * size.1 as usize * 4);
        static NEXT_IMAGE: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_IMAGE.fetch_add(1, Ordering::Relaxed),
            pixels: pixels.into(),
            size,
        }
    }

    pub fn paint(&self, target: &mut Raster, origin: (i32, i32)) {
        target.blend_rgba(origin, self.size, &self.pixels);
    }
}

pub struct Sprite {
    image: Image,
    bounds: Rect,
}

impl Sprite {
    #[cfg(any(test, feature = "vulkan"))]
    pub(crate) fn paint(&self, target: &mut Raster) {
        self.image.paint(target, self.bounds.loc.into());
    }

    pub fn at(image: &Image, origin: (i32, i32)) -> Self {
        Self {
            bounds: Rect::new(origin.into(), image.size.into()),
            image: image.clone(),
        }
    }
}

impl PartialEq for Sprite {
    fn eq(&self, other: &Self) -> bool {
        self.bounds == other.bounds && self.image.id == other.image.id
    }
}

#[derive(Clone, Copy)]
struct Placement {
    // Stable across repacks without keeping source pixels alive on the render thread.
    image: u64,
    region: AtlasRegion,
}

impl Placement {
    fn unchanged(&self, other: &Self) -> bool {
        self.image == other.image && self.region.destination == other.region.destination
    }
}

#[derive(Clone)]
pub struct Page {
    #[cfg(feature = "vulkan")]
    pub(crate) opacity: u8,
    buffer: MemoryRenderBuffer,
    regions: Box<[Placement]>,
}

fn area(bounds: Rect) -> i64 {
    i64::from(bounds.size.w) * i64::from(bounds.size.h)
}

impl Page {
    /// An already packed indicator needs no raster copy. Its damage is
    /// tracked by the render worker, outside the retained placement diff.
    #[cfg(feature = "vulkan")]
    pub(crate) fn indicator(buffer: &MemoryRenderBuffer, destination: Rect) -> Option<Self> {
        let size = buffer.memory().size();
        if (size.w, size.h) != (destination.size.w, destination.size.h) {
            return None;
        }
        Some(Self {
            buffer: buffer.clone(),
            #[cfg(feature = "vulkan")]
            opacity: 255,
            regions: Box::new([Placement {
                image: 0,
                region: AtlasRegion { source: (0, 0).into(), destination },
            }]),
        })
    }

    /// Vulkan reads the same immutable RGBA allocation as GLES. A position-only
    /// update replaces the regions, not the texels.
    #[cfg(feature = "vulkan")]
    pub(crate) fn pixels(&self) -> smithay::backend::renderer::element::memory::MemoryBuffer {
        self.buffer.memory()
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn placements(&self) -> impl ExactSizeIterator<Item = &AtlasRegion> {
        self.regions.iter().map(|p| &p.region)
    }

    fn prepare(&self, renderer: &mut GlesRenderer) -> Result<PreparedPage<'_>, GlesError> {
        Ok(PreparedPage {
            texture: self.buffer.import_texture(renderer)?,
            regions: &self.regions,
        })
    }

    /// Pack a prefix in submission order. Repeated windows can share a single icon.
    fn pack(sprites: &[Sprite]) -> (Self, i64) {
        use std::collections::{HashMap, hash_map::Entry};
        let mut images = HashMap::new();
        let mut regions = Vec::new();
        let (mut width, mut height) = (0_i32, 0_i32);
        let mut occupied = 0;
        for sprite in sprites {
            let (_, x) = match images.entry(sprite.image.id) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    let (w, h) = sprite.image.size;
                    let next_width = width.saturating_add(w);
                    let next_height = height.max(h);
                    let used = occupied + area(sprite.bounds);
                    if !regions.is_empty()
                        && (next_width > PAGE_EDGE
                            || next_height > PAGE_EDGE
                            || i64::from(next_width) * i64::from(next_height)
                                > MAX_AREA_RATIO * used)
                    {
                        break;
                    }
                    let location = (&sprite.image, width);
                    entry.insert(location);
                    (width, height, occupied) = (next_width, next_height, used);
                    location
                }
            };
            regions.push(Placement {
                image: sprite.image.id,
                region: AtlasRegion { source: (x, 0).into(), destination: sprite.bounds },
            });
        }
        let mut pixels = Raster::new((width, height), 1.);
        for (image, x) in images.into_values() {
            for (row, source) in image
                .pixels
                .chunks_exact(image.size.0 as usize * 4)
                .enumerate()
            {
                let offset = (row * width as usize + x as usize) * 4;
                pixels[offset..offset + source.len()].copy_from_slice(source);
            }
        }
        let page = Self {
            buffer: pixels.into_buffer(),
            #[cfg(feature = "vulkan")]
            opacity: 255,
            regions: regions.into_boxed_slice(),
        };
        (page, i64::from(width) * i64::from(height) * 4)
    }

    fn reposition(&self, sprites: &[Sprite]) -> Self {
        let regions = self
            .regions
            .iter()
            .zip(sprites)
            .map(|(placement, sprite)| Placement {
                image: placement.image,
                region: AtlasRegion { destination: sprite.bounds, ..placement.region },
            })
            .collect();
        Self {
            buffer: self.buffer.clone(),
            #[cfg(feature = "vulkan")]
            opacity: 255,
            regions,
        }
    }
}

fn placements(pages: &[Page]) -> impl DoubleEndedIterator<Item = &Placement> {
    pages.iter().flat_map(|page| page.regions.iter())
}

/// Damage changed placements in painter order, independently of atlas page boundaries.
pub fn damage_between(
    previous: &Arc<[Page]>,
    next: &Arc<[Page]>,
    output: Rect,
    damage: &mut crate::output_damage::DamageSet,
) {
    if Arc::ptr_eq(previous, next) {
        return;
    }
    let count = |pages: &[Page]| pages.iter().map(|page| page.regions.len()).sum::<usize>();
    let (before, after) = (count(previous), count(next));
    // An insertion shifts the list indices of a still-identical suffix.
    let suffix = if before == after {
        0
    } else {
        placements(previous).rev().zip(placements(next).rev())
            .take_while(|(a, b)| a.unchanged(b)).count()
    };
    let mut old = placements(previous).take(before - suffix);
    let mut new = placements(next).take(after - suffix);
    loop {
        let pair = (old.next(), new.next());
        match pair {
            (None, None) => break,
            (Some(a), Some(b)) if a.unchanged(b) => continue,
            (a, b) => {
                for placement in a.into_iter().chain(b) {
                    if let Some(visible) = placement.region.destination.intersection(output) {
                        damage.add(visible);
                    }
                }
            }
        }
    }
}

pub struct PreparedPage<'a> {
    texture: GlesTexture,
    regions: &'a [Placement],
}

/// Import each visible page once for the whole set of framebuffer scissors.
pub fn prepare_pages<'a>(
    renderer: &mut GlesRenderer,
    pages: impl IntoIterator<Item = &'a Page>,
    clips: &[Rect],
) -> Result<Vec<PreparedPage<'a>>, GlesError> {
    pages
        .into_iter()
        .filter(|page| {
            page.regions
                .iter()
                .any(|r| clips.iter().any(|c| c.overlaps(r.region.destination)))
        })
        .map(|page| page.prepare(renderer))
        .collect()
}

impl PreparedPage<'_> {
    /// The frame's scissor clips partially visible images. Preserve their source
    /// mapping and painter order when selecting the instances for this draw.
    pub fn draw(&self, frame: &mut GlesFrame<'_, '_>, clip: Rect) -> Result<(), GlesError> {
        frame.render_texture_atlas_regions(
            &self.texture,
            self.regions.iter().map(|p| &p.region).filter(|r| clip.overlaps(r.destination)),
        )
    }
}

#[derive(Default)]
struct Snapshot {
    sprites: Vec<Sprite>,
    pages: Arc<[Page]>,
    bytes: i64,
}

#[derive(Default)]
pub struct RetainedBatch<const HISTORY: usize> {
    current: Snapshot,
    previous: std::collections::VecDeque<Snapshot>,
}

pub type SpriteBatch = RetainedBatch<1>;
/// Up to eight recent title layouts including the visible one.
pub type CaptionBatch = RetainedBatch<7>;

impl<const HISTORY: usize> RetainedBatch<HISTORY> {
    pub fn pages(&self) -> Arc<[Page]> {
        self.current.pages.clone()
    }

    pub fn replace(&mut self, sprites: Vec<Sprite>) {
        if self.current.sprites == sprites {
            return;
        }
        if sprites.is_empty() {
            *self = Self::default();
            return;
        }
        if let Some(index) = self.previous.iter().position(|s| s.sprites == sprites) {
            let next = self.previous.remove(index).unwrap();
            self.publish(next);
            return;
        }
        // Position belongs to the scene snapshot. Moving the same images does
        // not change their texels or the buffer imported by the render thread.
        let same_images = |old: &Snapshot| {
            old.sprites.len() == sprites.len()
                && old
                    .sprites
                    .iter()
                    .zip(&sprites)
                    .all(|(a, b)| a.image.id == b.image.id)
        };
        if let Some(old) = std::iter::once(&self.current)
            .chain(self.previous.iter())
            .find(|old| same_images(old))
        {
            let mut remaining = sprites.as_slice();
            let pages = old
                .pages
                .iter()
                .map(|page| {
                    let (group, rest) = remaining.split_at(page.regions.len());
                    remaining = rest;
                    page.reposition(group)
                })
                .collect();
            self.publish(Snapshot {
                pages,
                bytes: old.bytes,
                sprites,
            });
            return;
        }
        let mut bytes = 0;
        let mut pages = Vec::new();
        let mut remaining = sprites.as_slice();
        while !remaining.is_empty() {
            let (page, allocation) = Page::pack(remaining);
            remaining = &remaining[page.regions.len()..];
            bytes += allocation;
            pages.push(page);
        }
        self.publish(Snapshot {
            sprites,
            pages: pages.into(),
            bytes,
        });
    }

    fn publish(&mut self, next: Snapshot) {
        let old = std::mem::replace(&mut self.current, next);
        if old.bytes == 0 || old.bytes > PREVIOUS_PAGE_BYTES {
            return;
        }
        self.previous.push_front(old);
        let mut bytes = 0;
        let keep = self.previous.iter().take(HISTORY).take_while(|snapshot| {
            bytes += snapshot.bytes;
            bytes <= PREVIOUS_PAGE_BYTES
        }).count();
        self.previous.truncate(keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_damage_covers_old_new_and_replaced_art_and_clips_at_output_edges() {
        let image = Image::rgba(vec![255; 4 * 8 * 4], (4, 8));
        let mut batch = SpriteBatch::default();
        let empty = batch.pages();
        batch.replace(vec![Sprite::at(&image, (-1, 0))]);
        let first = batch.pages();
        batch.replace(vec![Sprite::at(&image, (16, 16))]);
        let moved = batch.pages();
        let output = Rect::from_size((18, 18).into());
        let changes = |old, new| {
            let mut damage = crate::output_damage::DamageSet::default();
            damage_between(old, new, output, &mut damage);
            damage
        };
        assert_eq!(changes(&first, &first).pixels(), 0);
        assert_eq!(changes(&empty, &first).pixels(), 24);
        assert_eq!(changes(&first, &moved).pixels(), 28);
        assert_eq!(changes(&moved, &empty).pixels(), 4);
        let other = Image::rgba(vec![96; 4 * 8 * 4], (4, 8));
        batch.replace(vec![Sprite::at(&other, (16, 16))]);
        assert_eq!(changes(&moved, &batch.pages()).pixels(), 4);
    }

    #[test]
    fn middle_insertions_survive_atlas_repacking_without_damaging_unchanged_placements() {
        let output = Rect::from_size((128, 32).into());
        let dot = Image::rgba(vec![200; 16], (2, 2));
        let strip = Image::rgba(vec![128; PAGE_EDGE as usize * 4], (PAGE_EDGE, 1));
        let make = |insert| {
            let mut row = vec![Sprite::at(&dot, (2, 0))];
            if insert {
                row.push(Sprite::at(&strip, (-2000, 15)));
            }
            row.push(Sprite::at(&dot, (20, 4)));
            row.push(Sprite::at(&dot, (90, 5)));
            row
        };
        let mut batch = SpriteBatch::default();
        batch.replace(make(false));
        let first = batch.pages();
        batch.replace(make(true));
        let inserted = batch.pages();
        assert_eq!((first.len(), inserted.len()), (1, 3));
        for (a, b) in [(&first, &inserted), (&inserted, &first)] {
            let mut damage = crate::output_damage::DamageSet::default();
            damage_between(a, b, output, &mut damage);
            assert_eq!(damage.as_slice(), &[Rect::new((0, 15).into(), (48, 1).into())]);
        }
    }

    #[test]
    fn changed_sprite_regions_reconstruct_ordered_translucent_layers() {
        let size = (48, 24);
        let output = Rect::from_size(size.into());
        let red = Image::rgba([90, 0, 0, 100].repeat(64), (8, 8));
        let blue = Image::rgba([0, 0, 90, 100].repeat(64), (8, 8));
        let paint = |sprites: &[Sprite]| {
            let mut raster = Raster::new(size, 1.);
            for (i, pixel) in raster.chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(&[(i % 251) as u8, 20, 50, 255]);
            }
            for sprite in sprites { sprite.paint(&mut raster); }
            raster
        };
        let mut batch = SpriteBatch::default();
        let mut actual = paint(&[]);
        // Swap overlapping images, move two independent images, remove and clear.
        for positions in [
            vec![(&red, 1), (&blue, 4), (&red, 20), (&blue, 36)],
            vec![(&blue, 4), (&red, 1), (&red, 20), (&blue, 36)],
            vec![(&blue, -5), (&red, 1), (&red, 20), (&blue, 46)],
            vec![(&blue, -5), (&red, 20), (&blue, 46)],
            vec![],
        ] {
            let sprites: Vec<_> = positions.into_iter()
                .map(|(image, x)| Sprite::at(image, (x, 3))).collect();
            let expected = paint(&sprites);
            let previous = batch.pages();
            batch.replace(sprites);
            let mut damage = crate::output_damage::DamageSet::default();
            damage_between(&previous, &batch.pages(), output, &mut damage);
            for rect in damage.as_slice() {
                for y in rect.loc.y..rect.loc.y + rect.size.h {
                    let start = ((y * size.0 + rect.loc.x) * 4) as usize;
                    let end = start + rect.size.w as usize * 4;
                    actual[start..end].copy_from_slice(&expected[start..end]);
                }
            }
            assert_eq!(&actual[..], &expected[..]);
        }
    }

    #[test]
    fn pages_follow_painter_order_and_retain_only_matching_assets() {
        let image = Image::rgba(vec![96; 4 * 4 * 4], (4, 4));
        let layout = |last: &Image| {
            vec![
                Sprite::at(&image, (5, 0)),
                Sprite::at(&image, (0, 0)),
                Sprite::at(&image, (3, -1)),
                Sprite::at(last, (700, 2)),
            ]
        };
        let mut batch = SpriteBatch::default();
        batch.replace(layout(&image));
        let original = batch.pages();
        assert_eq!(
            original.iter().map(|p| p.regions.len()).collect::<Vec<_>>(),
            [4]
        );
        assert_eq!(original[0].regions[0].region.source.x, 0);
        assert_eq!(original[0].regions[0].region.destination.loc.x, 5);
        batch.replace(layout(&image));
        assert!(Arc::ptr_eq(&batch.pages(), &original));
        batch.replace(layout(&Image::rgba(vec![40; 4 * 4 * 4], (4, 4))));
        assert!(!Arc::ptr_eq(&batch.pages(), &original));
        batch.replace(layout(&image));
        assert!(Arc::ptr_eq(&batch.pages(), &original));
        batch.replace(Vec::new());
        assert!(batch.previous.is_empty());
        assert!(batch.pages().is_empty());
        assert_eq!(original[0].regions.len(), 4);
    }

    #[test]
    fn caption_history_reuses_recent_textures_and_evicts_by_total_bytes() {
        let mut batch = CaptionBatch::default();
        let image = |value| Image::rgba(vec![value; 128 * 256 * 4], (128, 256));
        let images: Vec<_> = (0..7).map(image).collect();
        let mut pages = Vec::new();
        for icon in &images {
            batch.replace(vec![Sprite::at(icon, (0, 0))]);
            pages.push(Arc::downgrade(&batch.pages()));
        }
        assert_eq!(batch.previous.len(), 4);
        assert!(pages[0].upgrade().is_none() && pages[1].upgrade().is_none());
        batch.replace(vec![Sprite::at(&images[2], (0, 0))]);
        assert!(Arc::ptr_eq(&batch.pages(), &pages[2].upgrade().unwrap()));
        batch.replace(Vec::new());
        assert!(pages.iter().all(|page| page.upgrade().is_none()));
    }

    #[test]
    fn oversized_history_is_released_and_distant_sprites_pack_tightly() {
        let image = Image::rgba(vec![0; 400 * 400 * 4], (400, 400));
        let small = Image::rgba(vec![255; 4], (1, 1));
        let mut batch = SpriteBatch::default();
        batch.replace(vec![Sprite::at(&image, (0, 0))]);
        let original = Arc::downgrade(&batch.pages());
        batch.replace(vec![
            Sprite::at(&small, (0, 0)),
            Sprite::at(&small, (2048, 0)),
        ]);
        assert_eq!(batch.pages().len(), 1);
        assert_eq!(batch.current.bytes, 4);
        assert!(original.upgrade().is_none());
    }

    #[test]
    fn packing_respects_edge_and_waste_limits_and_keeps_painter_order() {
        let strip = Image::rgba(vec![255; 2048 * 4], (2048, 1));
        let small = Image::rgba(vec![0; 4], (1, 1));
        let column = Image::rgba(vec![255; 80 * 4], (1, 80));
        let row = Image::rgba(vec![100; 80 * 4], (80, 1));
        let batch = [
            Sprite::at(&strip, (0, 0)),
            Sprite::at(&strip, (-300, 2)),
            Sprite::at(&small, (0, 0)),
            Sprite::at(&row, (0, 0)),
            Sprite::at(&column, (0, 0)),
        ];
        let mut sprites = SpriteBatch::default();
        sprites.replace(batch.into());
        let pages = sprites.pages();
        assert_eq!(
            pages.iter().map(|p| p.regions.len()).collect::<Vec<_>>(),
            [2, 2, 1]
        );
        assert_eq!(pages[0].regions[0].region.source, pages[0].regions[1].region.source);
        assert_eq!(pages[1].regions[1].region.source.x, 1);
        assert_eq!(sprites.current.bytes, (2048 + 81 + 80) * 4);
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn ordered_pages_match_individually_composited_textures() {
        use smithay::backend::{
            allocator::Fourcc,
            egl::{EGLContext, EGLDevice, EGLDisplay},
            renderer::{
                Bind, ExportMem, Frame, Offscreen, Renderer,
                gles::{Capability, GlesTexture},
            },
        };
        use smithay::utils::Transform;
        for instanced in [false, true] {
            let device = EGLDevice::enumerate().unwrap().next().expect("EGL device");
            let display = unsafe { EGLDisplay::new(device) }.unwrap();
            let ctx = EGLContext::new(&display).unwrap();
            let mut caps = unsafe { GlesRenderer::supported_capabilities(&ctx) }.unwrap();
            if !instanced {
                caps.retain(|c| *c != Capability::Instancing);
            }
            let mut renderer = unsafe { GlesRenderer::with_capabilities(ctx, caps) }.unwrap();

            let images: Vec<_> = (0..14)
                .map(|i| {
                    let data = (0..25)
                        .flat_map(|p| [p * 5, i * 7, p * 3, 127 + i])
                        .collect();
                    Image::rgba(data, (5, 5))
                })
                .collect();
            // Descending x, variable y, edge clipping and a final overlapping sprite.
            let scene = || {
                images
                    .iter()
                    .enumerate()
                    .map(|(i, img)| {
                        let x = if i == 13 { 9 } else { 82 - i as i32 * 7 };
                        Sprite::at(img, (x, i as i32 % 3 - 1))
                    })
                    .collect::<Vec<_>>()
            };
            let separate: Vec<_> = scene()
                .into_iter()
                .map(|sprite| {
                    let mut pixels = Raster::new(sprite.image.size, 1.);
                    sprite.image.paint(&mut pixels, (0, 0));
                    (pixels.into_buffer(), sprite.bounds)
                })
                .collect();
            let mut batch = SpriteBatch::default();
            batch.replace(scene());
            assert_eq!(batch.pages().len(), 1);
            assert_eq!(batch.pages()[0].regions.len(), 14);
            let rect = Rectangle::from_size((90, 12).into());
            let custom = renderer.compile_custom_texture_shader(include_str!("../../vendor/smithay/src/backend/renderer/gles/shaders/implicit/texture.frag"), &[]).unwrap();
            let mut render =
                |packed: bool, override_program: bool, transform: Transform, clips: &[Rect]| {
                    let pages = batch.pages();
                    let layers = prepare_pages(&mut renderer, pages.iter(), clips).unwrap();
                    let textures: Vec<_> = separate
                        .iter()
                        .map(|(b, dst)| (b.import_texture(&mut renderer).unwrap(), *dst))
                        .collect();
                    let mut tex: GlesTexture = renderer
                        .create_buffer(Fourcc::Abgr8888, (90, 12).into())
                        .unwrap();
                    let mut fb = renderer.bind(&mut tex).unwrap();
                    let mut frame = renderer.render(&mut fb, rect.size, transform).unwrap();
                    frame.clear([0.3, 0.5, 0.7, 1.].into(), &[rect]).unwrap();
                    if override_program {
                        frame.override_default_tex_program(custom.clone(), vec![]);
                    }
                    for &clip in clips {
                        if clip != rect {
                            assert_eq!(transform, Transform::Flipped180);
                            frame
                                .with_context(|gl| unsafe {
                                    gl.Scissor(
                                        clip.loc.x,
                                        rect.size.h - clip.loc.y - clip.size.h,
                                        clip.size.w,
                                        clip.size.h,
                                    );
                                })
                                .unwrap();
                        }
                        if packed {
                            for page in &layers {
                                page.draw(&mut frame, clip).unwrap();
                            }
                        } else {
                            for (texture, dst) in &textures {
                                frame
                                    .render_texture_from_to(
                                        texture,
                                        Rectangle::from_size(
                                            (dst.size.w as f64, dst.size.h as f64).into(),
                                        ),
                                        *dst,
                                        &[Rectangle::from_size(dst.size)],
                                        &[],
                                        Transform::Normal,
                                        1.,
                                        None,
                                        &[],
                                    )
                                    .unwrap();
                            }
                        }
                    }
                    drop(frame.finish().unwrap());
                    drop(fb);
                    let map = renderer
                        .copy_texture(
                            &tex,
                            Rectangle::from_size((90, 12).into()),
                            Fourcc::Abgr8888,
                        )
                        .unwrap();
                    renderer.map_texture(&map).unwrap().to_vec()
                };
            for transform in [Transform::Flipped180, Transform::_180, Transform::Flipped] {
                for custom in [false, true] {
                    let expected = render(false, custom, transform, &[rect]);
                    let actual = render(true, custom, transform, &[rect]);
                    assert!(
                        expected.chunks_exact(4).any(|p| p != &expected[..4]),
                        "fixture must draw visible sprites"
                    );
                    assert_eq!(
                        actual.iter().zip(&expected).position(|(a, b)| a != b),
                        None,
                        "instancing {instanced}, custom shader {custom}, transform {transform:?}"
                    );
                }
            }
            // Two scissors cross the same page. One includes overlapping translucent
            // images, the other intersects an image cut off at the framebuffer edge.
            let sparse = [
                Rect::new((10, 1).into(), (2, 3).into()),
                Rect::new((83, 0).into(), (3, 2).into()),
            ];
            for custom in [false, true] {
                let reference = render(false, custom, Transform::Flipped180, &sparse);
                let actual = render(true, custom, Transform::Flipped180, &sparse);
                assert_eq!(actual, reference);
                let colors = actual.chunks_exact(4);
                let background = &actual[actual.len() - 4..];
                let painted = colors.filter(|pixel| *pixel != background).count();
                assert!(
                    painted > 0 && painted <= 12,
                    "scissors must constrain all writes"
                );
            }

            let pages = [
                Page::pack(&[
                    Sprite::at(&images[0], (-2, -1)),
                    Sprite::at(&images[1], (80, 0)),
                ])
                .0,
                Page::pack(&[Sprite::at(&images[2], (34, 2))]).0,
            ];
            // The first page's two placements straddle a gap. Its bounding box covers
            // both clips but neither sprite touches any of their pixels.
            let clips = [
                Rect::new((3, 0).into(), (4, 4).into()),
                Rect::new((35, 3).into(), (2, 2).into()),
            ];
            let prepared = prepare_pages(&mut renderer, &pages, &clips).unwrap();
            assert_eq!(prepared.len(), 1);
            assert!(std::ptr::eq(prepared[0].regions, pages[1].regions.as_ref()));
            assert!(
                prepare_pages(&mut renderer, &pages, &[])
                    .unwrap()
                    .is_empty()
            );

            let original = batch.pages();
            let first_texture = original[0].prepare(&mut renderer).unwrap().texture.tex_id();
            let mut translated = scene();
            for sprite in &mut translated {
                sprite.bounds.loc.x += 7;
            }
            batch.replace(translated);
            let moved = batch.pages();
            assert_eq!(
                moved[0].prepare(&mut renderer).unwrap().texture.tex_id(),
                first_texture
            );
            assert_eq!(
                moved[0].regions[0].region.destination.loc.x,
                original[0].regions[0].region.destination.loc.x + 7
            );
        }
    }
}
