//! Per-output client import and damage cache, independent of WSI and KMS.
//! Imports live through the reader's command fence; retained state owns no
//! client attachments. Commit stamps only after successful submission.
use super::{
    Error, PhysicalDevice,
    frames::{Frames, Slot},
    sampled_present::{Band, Client, LayerTexture},
    vk,
};
use crate::{
    client_scene::{LayerStamp, LayerStorage, SampledBackdrop, SampledScene},
    output_damage::{DamageSet, Region},
    shell_ui::raster_texture::Upload,
};
use smithay::{
    backend::allocator::{Buffer, dmabuf::Dmabuf},
    reexports::ash::Device,
};
use std::fs::File;

pub(super) struct ClientDraw<'a> {
    pub scene: &'a SampledScene,
    sources: Vec<super::texture::Source>,
    pub acquires: Vec<std::os::fd::OwnedFd>,
}

impl ClientDraw<'_> {
    fn layers<'a>(&'a self, staged: &'a [LayerTexture], wallpaper: Option<&'a super::wallpaper::Wallpaper>, bands: &'a [Option<Band>; 2]) -> Result<Vec<Client<'a>>, Error> {
        let mut imported = self.sources.iter();
        let mut staged = staged.iter();
        let black = self.scene.backdrop != SampledBackdrop::Replaced;
        let mut layers = Vec::with_capacity(self.scene.layers.len() + usize::from(black) + usize::from(self.scene.gradient.is_some()) + self.scene.filters.iter().flatten().count() + usize::from(self.scene.focus.is_some()));
        if self.scene.backdrop == SampledBackdrop::Wallpaper {
            layers.push(wallpaper.ok_or("missing Vulkan wallpaper")?.layer());
        } else if black {
            layers.push(Client::black(self.scene.output_size));
        }
        for layer in &self.scene.layers {
            layers.push(match &layer.storage {
                LayerStorage::Prime(_) => Client::Prime(
                    imported.next().ok_or("missing PRIME texture")?,
                    super::sampled_present::layer_sample(layer),
                ),
                LayerStorage::Solid(rgba) => {
                    Client::Solid(*rgba, super::sampled_present::layer_sample(layer))
                }
                LayerStorage::Shm => Client::Shm(staged.next().ok_or(InvalidShm)?),
            });
        }
        if let Some(gradient) = self.scene.gradient {
            layers.push(Client::Gradient(gradient));
        }
        for (filter, band) in self.scene.filters.iter().zip(bands) {
            if let Some(panel) = filter {
                layers.push(Client::Backdrop(band.as_ref().ok_or("missing backdrop band")?, panel));
            }
        }
        if let Some((outline, scale)) = self.scene.focus {
            layers.push(Client::Focus(outline, scale));
        }
        Ok(layers)
    }
}

struct ShmUpload {
    frames: Frames,
    textures: Vec<LayerTexture>,
}

impl ShmUpload {
    fn matches(&self, scene: &SampledScene) -> bool {
        self.textures.len() == scene.staged().count()
            && self
                .textures
                .iter()
                .zip(scene.staged())
                .all(|(texture, layer)| {
                    let extent = texture.source.extent;
                    (extent.width as i32, extent.height as i32) == layer.raster.into()
                })
    }
}

#[derive(Debug)]
pub(super) struct InvalidShm;
impl std::fmt::Display for InvalidShm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "fullscreen SHM became unavailable")
    }
}
impl std::error::Error for InvalidShm {}

/// Lazy per-output budget: a 4K XRGB frame fits; unbounded client sizes
/// never allocate an equally unbounded staging ring.
fn shm_bytes((width, height): (i32, i32)) -> Option<usize> {
    let bytes = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)?;
    (1..=32 * 1024 * 1024).contains(&bytes).then_some(bytes)
}

fn upload_budget(mut sizes: impl Iterator<Item = (i32, i32)>, limit: u32) -> Option<usize> {
    let bytes = sizes.try_fold(0usize, |total, size| {
        let bytes = shm_bytes(size)?;
        if size.0 as u32 > limit || size.1 as u32 > limit {
            return None;
        }
        total.checked_add(bytes)
    })?;
    (1..=32 * 1024 * 1024).contains(&bytes).then_some(bytes)
}

#[test]
fn fullscreen_upload_budget_counts_children_and_device_limits() {
    assert_eq!(
        upload_budget([(800, 600), (100, 64)].into_iter(), 4096),
        Some(1_945_600)
    );
    for sizes in [
        vec![],
        vec![(3840, 2160), (800, 600)],
        vec![(5120, 3)],
        vec![(1, 1), (-1, 2)],
    ] {
        assert_eq!(upload_budget(sizes.into_iter(), 4096), None);
    }
}

#[test]
fn fullscreen_shm_staging_is_bounded_and_checked() {
    assert_eq!(shm_bytes((3840, 2160)), Some(33_177_600));
    for size in [(0, 1), (-1, 1), (7680, 4320), (i32::MAX, i32::MAX)] {
        assert!(shm_bytes(size).is_none());
    }
}

fn damage_outline(damage: &mut DamageSet, output: Region, outer: Region, inset: i32) {
    // A newly mapped window can still have empty geometry. Smithay sizes
    // must be nonnegative even when the inner rectangle would be discarded.
    if outer.is_empty() { return; }
    let Some(visible) = outer.intersection(output) else { return };
    if outer.size.w.min(outer.size.h) <= 2 * inset {
        damage.add(visible);
        return;
    }
    let inner = Region::new(
        (outer.loc.x + inset, outer.loc.y + inset).into(),
        (outer.size.w - 2 * inset, outer.size.h - 2 * inset).into(),
    );
    for edge in visible.subtract_rect(inner) { damage.add(edge); }
}

#[test]
fn outline_damage_handles_empty_and_thin_windows_before_insetting() {
    let output = Region::from_size((100, 80).into());
    let mut damage = DamageSet::default();
    damage_outline(&mut damage, output, Region::default(), 20);
    assert_eq!(damage.pixels(), 0);
    let narrow = Region::new((-3, 5).into(), (8, 60).into());
    damage_outline(&mut damage, output, narrow, 20);
    assert_eq!(damage.pixels(), 5 * 60);
    let mut damage = DamageSet::default();
    damage_outline(&mut damage, output, output, 5);
    assert_eq!(damage.pixels(), 100 * 80 - 90 * 70);
}

#[derive(Default)]
pub(super) struct ClientCache {
    shm: Option<ShmUpload>,
    layer_stamps: Vec<LayerStamp>,
    wallpaper: Option<super::wallpaper::Wallpaper>,
    presented_wallpaper: Option<crate::wallpaper::Background>,
    panel: Option<(Region, u64)>,
    bands: [Option<Band>; 2],
    filters: [Option<crate::client_scene::PanelBlur>; 2],
    gradient: Option<crate::client_scene::PanelGradient>,
    focus: Option<(crate::shell_ui::rounded::Rounded, f64)>,
    pub upload: Upload,
}

impl ClientCache {
    // Import only with the exact committed attachment's acquire fence.
    // Import failure leaves the fallback scene intact.
    fn import_prime(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        attachment: &smithay::backend::renderer::utils::Buffer,
        layout: &Dmabuf,
        linear: bool,
    ) -> Result<Option<(super::texture::Source, std::os::fd::OwnedFd)>, Error> {
        let acquire = match attachment.export_acquire_sync_file() {
            Ok(Some(fd)) => fd,
            Ok(None) => return Ok(None),
            Err(error) => {
                // Re-enter the existing synchronized GLES renderer with the
                // original attachment; never sample without the required wait.
                eprintln!("Vulkan acquire export unavailable, using GLES: {error}");
                return Ok(None);
            }
        };
        let extent = vk::Extent2D {
            width: layout.width(),
            height: layout.height(),
        };
        let source = match super::texture::Source::from_client(
            gpu,
            device,
            family,
            layout.clone(),
            extent,
            linear,
        ) {
            Ok(source) => source,
            Err(error)
                if matches!(
                    error.downcast_ref::<vk::Result>().copied(),
                    None | Some(
                        vk::Result::ERROR_FORMAT_NOT_SUPPORTED
                            | vk::Result::ERROR_INVALID_EXTERNAL_HANDLE
                            | vk::Result::ERROR_INVALID_DRM_FORMAT_MODIFIER_PLANE_LAYOUT_EXT
                    )
                ) =>
            {
                eprintln!("Vulkan client import unavailable, using GLES: {error}");
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Ok(Some((source, acquire)))
    }

    pub fn prepare<'a>(
        &mut self,
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        scene: &'a SampledScene,
    ) -> Result<Option<ClientDraw<'a>>, Error> {
        self.upload = Upload::default();
        let mut sources = Vec::new();
        let mut acquires = Vec::new();
        let mut allocations = Vec::new();
        let prime_count = scene
            .layers
            .iter()
            .filter(|layer| matches!(layer.storage, LayerStorage::Prime(_)))
            .count();
        for layer in &scene.layers {
            let LayerStorage::Prime(layout) = &layer.storage else {
                continue;
            };
            if prime_count > 1 {
                // Two views of one allocation would acquire ownership twice.
                // Keep aliases on the existing synchronized fallback instead.
                use std::os::unix::fs::MetadataExt;
                let Some(meta) = layout
                    .handles()
                    .next()
                    .and_then(|fd| File::from(fd.try_clone_to_owned().ok()?).metadata().ok())
                else {
                    return Ok(None);
                };
                let key = (meta.dev(), meta.ino());
                if allocations.contains(&key) {
                    return Ok(None);
                }
                allocations.push(key);
            }
            let Some((source, fd)) =
                Self::import_prime(gpu, device, family, &layer.buffer, layout, layer.filtered())?
            else {
                return Ok(None);
            };
            sources.push(source);
            acquires.push(fd);
        }
        if let Some(key) = &scene.wallpaper
            && self.wallpaper.as_ref().is_none_or(|paper| &paper.key != key)
        {
            match super::wallpaper::Wallpaper::new(gpu, device, family, key) {
                Ok(paper) => self.wallpaper = Some(paper),
                Err(error) if error.downcast_ref::<vk::Result>() == Some(&vk::Result::ERROR_DEVICE_LOST) =>
                    return Err(error),
                Err(error) => {
                    eprintln!("Vulkan wallpaper unavailable, using GLES: {error}");
                    return Ok(None);
                }
            }
        }
        for (filter, slot) in scene.filters.iter().zip(&mut self.bands) {
            let Some(panel) = filter else { continue };
            let levels = panel.pyramid_depths().max();
            if levels.unwrap_or(0) > crate::client_scene::PanelBlur::MAX_LEVELS { return Ok(None); }
            let size = vk::Extent2D {
                width: scene.output_size.w as u32,
                height: (panel.rows() + panel.local_halo().unwrap_or(scene.output_size.h)
                    + panel.footprint().ceil() as i32 + 1).min(scene.output_size.h) as u32,
            };
            if slot.as_ref().is_none_or(|band| !band.matches(size, levels, panel)) {
                match Band::new(gpu, device, size, levels, panel) {
                    Ok(band) => *slot = Some(band),
                    Err(error) if error.downcast_ref::<vk::Result>() == Some(&vk::Result::ERROR_DEVICE_LOST) =>
                        return Err(error),
                    Err(error) => {
                        eprintln!("Vulkan panel blur unavailable, using GLES: {error}");
                        return Ok(None);
                    }
                }
            }
            if let Err(error) = slot.as_mut().unwrap().update_overlays(gpu, device, family, panel) {
                if error.downcast_ref::<vk::Result>() == Some(&vk::Result::ERROR_DEVICE_LOST) {
                    return Err(error);
                }
                eprintln!("Vulkan panel overlay unavailable, using GLES: {error}");
                return Ok(None);
            }
        }
        let draw = ClientDraw {
            scene,
            sources,
            acquires,
        };
        if scene.staged().next().is_none() {
            return Ok(Some(draw));
        }
        let limit = gpu.limits().max_image_dimension2_d;
        let Some(bytes) = upload_budget(scene.staged().map(|l| l.raster.into()), limit) else {
            return Ok(None);
        };
        if self
            .shm
            .as_ref()
            .is_none_or(|upload| !upload.matches(scene))
        {
            // The previous submissions have retired. Preserve only textures
            // which still have an exact match in the new visible stack. Drop
            // the old ring and all other images before replacing them.
            let mut saved: Vec<_> = scene.staged().map(|_| None).collect();
            if let Some(old) = self.shm.take() {
                for texture in old.textures {
                    if let Some(previous) = texture.previous
                        && let Some(stamp) = self.layer_stamps.get(previous)
                        && let Some(i) = scene.staged().position(|layer| stamp.same_pixels(layer))
                    {
                        saved[i] = Some((previous, texture.source));
                    }
                }
            }
            let mut allocate = || -> Result<ShmUpload, Error> {
                let mut offset = 0;
                let mut textures = Vec::with_capacity(saved.len());
                for (layer, saved) in scene.staged().zip(&mut saved) {
                    let size = layer.raster;
                    let extent = vk::Extent2D {
                        width: size.w as u32,
                        height: size.h as u32,
                    };
                    let end = offset + shm_bytes(size.into()).ok_or(InvalidShm)?;
                    let (previous, source) = match saved.take() {
                        Some((index, texture)) => (Some(index), texture),
                        None => (None, super::texture::Source::new(gpu, device, extent)?),
                    };
                    textures.push(LayerTexture {
                        range: offset..end,
                        source,
                        previous,
                        sample: super::sampled_present::layer_sample(layer),
                        upload: None,
                    });
                    offset = end;
                }
                Ok(ShmUpload {
                    frames: Frames::new(
                        gpu,
                        device,
                        family,
                        // PRIME siblings can enter without reallocating SHM images.
                        bytes
                            + super::quad::TEXTURE_STRIDE * SampledScene::INSTANCE_LIMIT
                            + super::sampled_present::COLOR_BYTES,
                    )?,
                    textures,
                })
            };
            match allocate() {
                Ok(upload) => self.shm = Some(upload),
                Err(error)
                    if error.downcast_ref::<vk::Result>()
                        != Some(&vk::Result::ERROR_DEVICE_LOST) =>
                {
                    eprintln!("Vulkan SHM staging unavailable, using GLES: {error}");
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(Some(draw))
    }

    pub fn stage<'a>(
        &'a mut self,
        gpu: &PhysicalDevice,
        draw: &'a ClientDraw<'_>,
        frames: &'a mut Frames,
    ) -> Result<(Vec<Client<'a>>, &'a mut Slot), Error> {
        if draw.scene.staged().next().is_none() {
            return Ok((draw.layers(&[], self.wallpaper.as_ref(), &self.bands)?, frames.begin()?));
        }
        let scene = draw.scene;
        let upload = self.shm.as_mut().ok_or(InvalidShm)?;
        // Swapping two equal-sized children does not change the
        // allocation layout. Keep each texture with its own texels.
        for (i, layer) in scene.staged().enumerate() {
            if let Some(j) = upload.textures.iter().position(|texture| {
                texture
                    .previous
                    .and_then(|p| self.layer_stamps.get(p))
                    .is_some_and(|stamp| stamp.same_pixels(layer))
            }) && i != j
            {
                upload.textures.swap(i, j);
            }
        }
        let slot = upload.frames.begin()?;
        let pixels = slot.mapped()?;
        // Copy all changed layers before submitting. A bad pool,
        // stale attachment or unsupported format rejects the entire
        // client draw without sampling any previous layer contents.
        for (layer, texture) in scene.staged().zip(&mut upload.textures) {
            if !texture.source.select_filter(gpu, layer.filtered())? {
                eprintln!("Vulkan SHM format lacks linear filtering, using GLES");
                return Err(InvalidShm.into());
            }
            texture.sample = super::sampled_present::layer_sample(layer);
            texture.upload =
                if let Some(stamp) = texture.previous.and_then(|i| self.layer_stamps.get(i)) {
                    stamp.upload_region(layer)
                } else {
                    Some(smithay::utils::Rectangle::from_size(layer.raster))
                };
            let Some(region) = texture.upload else {
                continue;
            };
            let packed =
                smithay::wayland::shm::with_buffer_contents(&layer.buffer, |pool, len, info| {
                    use smithay::reexports::wayland_server::protocol::wl_shm::Format;
                    // The snapshot already proved coverage or required a black clear.
                    if !matches!(info.format, Format::Xrgb8888 | Format::Argb8888)
                        || (info.width, info.height) != layer.raster.into()
                    {
                        return None;
                    }
                    let target = &mut pixels[texture.range.clone()];
                    unsafe { super::upload::pack_region(pool, len, info, region, target) }.ok()
                });
            let Ok(Some(bytes)) = packed else {
                return Err(InvalidShm.into());
            };
            self.upload.calls += 1;
            self.upload.bytes += bytes;
        }
        Ok((draw.layers(&upload.textures, self.wallpaper.as_ref(), &self.bands)?, slot))
    }

    pub fn leave_stack(&mut self) {
        // The background owns no client attachments and can survive a popup.
        self.shm = None;
        if self.wallpaper.as_ref().is_some_and(|paper| paper.pending_upload()) {
            self.wallpaper = None;
        }
        self.layer_stamps.clear();
        self.panel = None;
        self.gradient = None;
        self.focus = None;
        self.filters = Default::default();
        self.bands = Default::default();
        self.presented_wallpaper = None;
    }

    pub fn active(&self) -> bool {
        !self.layer_stamps.is_empty() || self.presented_wallpaper.is_some()
    }

    pub fn unchanged(&self, scene: &SampledScene) -> bool {
        self.active() && self.focus == scene.focus && self.filters == scene.filters && self.gradient == scene.gradient && self.panel == scene.panel && self.presented_wallpaper == scene.wallpaper
            && scene.layers.iter().map(LayerStamp::from).eq(self.layer_stamps.iter().cloned())
    }

    pub fn changes(
        &mut self,
        scene: &SampledScene,
        previous: Option<Region>,
        foreground: Option<Region>,
    ) -> (DamageSet, Vec<LayerStamp>) {
        let output = Region::from_size(scene.output_size);
        let (mut damage, next) = scene.changes(&self.layer_stamps, output);
        if scene.wallpaper != self.presented_wallpaper {
            damage = output.into();
        }
        // Only the visible desktop feeds the filter. Aged swapchain repairs,
        // panel text and indicator fades can reuse the last filtered image.
        let desktop = damage.clone();
        for ((filter, previous_filter), slot) in scene.filters.iter().zip(&self.filters).zip(&mut self.bands) {
            let Some(panel) = filter else {
                *slot = None;
                continue;
            };
            let mut invalidate = previous_filter.as_ref().is_none_or(|old| !old.same_filter(panel));
            let support = panel.local_halo().map(|extra| panel.footprint() + extra as f32);
            // A shared image spans both crops, but only edits within each
            // crop's sampling footprint can change the pixels we display.
            let consumers = (panel.height > 0).then_some((0, 0, scene.output_size.w, panel.height))
                .into_iter().chain(panel.popup.map(|popup| popup.rect));
            for bounds in consumers {
                for &dirty in desktop.as_slice() {
                    let affected = match support {
                        Some(radius) => crate::effects::gaussian_damage(bounds, dirty, radius),
                        None => Some(bounds),
                    };
                    if let Some((x, y, w, h)) = affected
                        && let Some(visible) = Region::new((x, y).into(), (w, h).into()).intersection(output)
                    {
                        invalidate = true;
                        damage.add(visible);
                    }
                }
            }
            if let Some(band) = slot {
                if invalidate { band.wave_ready = false; }
                if invalidate || previous_filter.as_ref() != Some(panel) { band.valid = false; }
            }
        }
        // The outline is above the filtered backdrop. Its movement must
        // repair both sets of edges without invalidating the blur cache.
        if self.focus != scene.focus {
            for (outline, scale) in self.focus.into_iter().chain(scene.focus) {
                let (x, y, w, h) = crate::output_scale::rect(outline.bounds, scale);
                let width = outline.stroke.unwrap().1;
                let inset = ((width + outline.radius) * scale as f32).ceil() as i32 + 1;
                damage_outline(&mut damage, output, Region::new((x, y).into(), (w, h).into()), inset);
            }
        }
        let panel_changed = self.filters != scene.filters || self.gradient != scene.gradient || self.panel != scene.panel;
        let panels = self.panel.into_iter().chain(scene.panel)
            .filter(|_| panel_changed).map(|(bounds, _)| bounds);
        for area in previous.into_iter().chain(foreground).chain(panels) {
            if let Some(visible) = area.intersection(output) {
                damage.add(visible);
            }
        }
        (damage, next)
    }

    pub fn presented(&mut self, scene: &SampledScene, next: Vec<LayerStamp>) {
        if scene.staged().next().is_none() {
            self.shm = None;
        } else if let Some(upload) = self.shm.as_mut() {
            let indices = scene
                .layers
                .iter()
                .enumerate()
                .filter_map(|(i, layer)| layer.staged().then_some(i));
            for (texture, index) in upload.textures.iter_mut().zip(indices) {
                texture.previous = Some(index);
            }
        }
        if scene.wallpaper.is_some() && let Some(paper) = &mut self.wallpaper {
            paper.presented();
        }
        self.presented_wallpaper.clone_from(&scene.wallpaper);
        self.panel = scene.panel;
        self.gradient = scene.gradient;
        self.focus = scene.focus;
        if self.filters != scene.filters {
            self.filters.clone_from(&scene.filters);
        }
        // A failed submission or flip must never publish new cache contents.
        for (slot, filter) in self.bands.iter_mut().zip(&scene.filters) {
            if let (Some(band), Some(panel)) = (slot, filter) {
                band.presented(panel);
            }
        }
        self.layer_stamps = next;
    }
}
