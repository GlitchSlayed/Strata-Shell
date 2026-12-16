//! Nested Vulkan WSI with a shared GLES composition image during renderer migration.
use super::sampled_present::{Client, LayerTexture};
use super::{
    Error, LogicalDevice, PhysicalDevice, dmabuf::Imported, frames::Frames, khr, nested,
    open_device, vk,
};
use crate::{
    client_scene::SampledScene,
    output_damage::{DamageHistory, DamageSet, Region},
};
use smithay::{
    backend::{
        allocator::{Buffer, Modifier, dmabuf::Dmabuf, gbm::GbmDevice},
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, Frame, Renderer,
            gles::{GlesRenderer, GlesTarget},
        },
        winit::WinitHost,
    },
    reexports::ash::Device,
    utils::{Physical, Size, Transform},
};
use std::{
    fs::File,
    os::fd::{AsRawFd, IntoRawFd},
};

// Field order keeps the physical device's instance alive through device and surface destruction.
pub(crate) struct Presentation {
    output: Option<Output>,
    expected: Option<Vec<u8>>,
    partial_checks: usize,
    sampled: bool,
    modifiers: Vec<Modifier>,
    client_active: bool,
    pub renderer: GlesRenderer,
    gbm: GbmDevice<File>,
    family: u32,
    device: LogicalDevice,
    surface: nested::Surface,
    gpu: PhysicalDevice,
}

enum Transfer {
    Blit(Imported),
    Sampled(Box<super::sampled_present::Sampled>),
}

struct ClientDraw<'a> {
    scene: &'a SampledScene,
    sources: &'a [super::texture::Source],
    acquires: Vec<std::os::fd::OwnedFd>,
}

impl<'a> ClientDraw<'a> {
    fn layers(&self, staged: &'a [LayerTexture]) -> Result<Vec<Client<'a>>, Error> {
        let mut imported = self.sources.iter();
        let mut staged = staged.iter();
        let mut layers = Vec::with_capacity(self.scene.layers.len());
        for layer in &self.scene.layers {
            layers.push(if layer.prime.is_some() {
                Client::Prime(
                    imported.next().ok_or("missing PRIME texture")?,
                    super::sampled_present::layer_sample(layer),
                )
            } else {
                Client::Shm(staged.next().ok_or(InvalidShm)?)
            });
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
struct InvalidShm;
impl std::fmt::Display for InvalidShm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "fullscreen SHM became unavailable")
    }
}
impl std::error::Error for InvalidShm {}

struct Output {
    device: Device,
    api: khr::swapchain::Device,
    chain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    presented: Vec<vk::Semaphore>,
    producers: Vec<vk::Semaphore>,
    frames: Frames,
    source: Transfer,
    shm: Option<ShmUpload>,
    layer_stamps: Vec<crate::client_scene::LayerStamp>,
    client_pixels: [i64; 2],
    client_upload: crate::shell_ui::raster_texture::Upload,
    views: Vec<vk::ImageView>,
    stage: Dmabuf,
    size: Size<i32, Physical>,
    recreate: bool,
    ages: Vec<Option<usize>>,
    history: DamageHistory,
}

impl Drop for Output {
    fn drop(&mut self) {
        // Called only at resize and shutdown. Presentation can outlive the copy fence.
        unsafe {
            let _ = self.device.device_wait_idle();
            for sem in self.presented.drain(..) {
                self.device.destroy_semaphore(sem, None);
            }
            for view in self.views.drain(..) {
                self.device.destroy_image_view(view, None);
            }
            for sem in self.producers.drain(..) {
                self.device.destroy_semaphore(sem, None);
            }
            self.api.destroy_swapchain(self.chain, None);
        }
    }
}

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

impl Presentation {
    pub fn new(host: WinitHost, sampled: bool) -> Result<Self, Error> {
        let instance = nested::instance()?;
        let surface = nested::Surface::from_host(&instance, host)?;
        Self::create(&instance, surface, false, sampled)
    }

    fn create(
        instance: &super::Instance,
        surface: nested::Surface,
        verify: bool,
        sampled: bool,
    ) -> Result<Self, Error> {
        let mut failures = Vec::new();
        for gpu in PhysicalDevice::enumerate(instance)? {
            let prepare = || -> Result<_, Error> {
                let path = gpu
                    .render_node()?
                    .and_then(|node| node.dev_path())
                    .ok_or("no render node")?;
                let open = || -> Result<_, Error> {
                    Ok(GbmDevice::new(
                        File::options().read(true).write(true).open(&path)?,
                    )?)
                };
                let display = unsafe { EGLDisplay::new(open()?)? };
                let renderer = crate::presentation::renderer(EGLContext::new(&display)?)?;
                let (device, family) =
                    open_device(&gpu, Some(&surface), super::Probe::LinuxInterop)?;
                let device = LogicalDevice(device);
                let modifiers = if sampled {
                    super::modifiers::sampled(&gpu, &renderer)?
                } else {
                    vec![Modifier::Linear]
                };
                Ok((renderer, device, family, open()?, modifiers))
            };
            match prepare() {
                Ok((renderer, device, family, gbm, modifiers)) => {
                    eprintln!(
                        "Nested Vulkan presentation on {} with GLES composition via {}",
                        gpu.name(),
                        if sampled { "sampled quads" } else { "blit" }
                    );
                    let mut result = Self {
                        output: None,
                        expected: verify.then(Vec::new),
                        partial_checks: 0,
                        sampled,
                        modifiers,
                        client_active: false,
                        renderer,
                        device,
                        family,
                        gbm,
                        surface,
                        gpu,
                    };
                    result.resize(result.size())?;
                    return Ok(result);
                }
                Err(error) => failures.push(format!("{}: {error}", gpu.name())),
            }
        }
        Err(format!("no compatible Vulkan presenter: {}", failures.join(", ")).into())
    }

    pub fn size(&self) -> Size<i32, Physical> {
        <(i32, i32)>::from(self.surface.host.window().surface_size()).into()
    }

    // Once the producer can render to an advertised layout, an import or
    // pipeline failure is an error, not a reason to skip verification.
    fn import_stage(
        &self,
        stage: &Dmabuf,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Transfer, Error> {
        let device = &self.device.0;
        Ok(if self.sampled {
            Transfer::Sampled(Box::new(super::sampled_present::Sampled::new(
                &self.gpu,
                device,
                self.family,
                stage.clone(),
                format,
                extent,
            )?))
        } else {
            Transfer::Blit(Imported::new(
                &self.gpu,
                device,
                stage.clone(),
                vk::ImageUsageFlags::TRANSFER_SRC,
            )?)
        })
    }

    fn resize(&mut self, size: Size<i32, Physical>) -> Result<(), Error> {
        let width = u32::try_from(size.w)?;
        let height = u32::try_from(size.h)?;
        let mut usage = if self.sampled {
            vk::ImageUsageFlags::COLOR_ATTACHMENT
        } else {
            vk::ImageUsageFlags::TRANSFER_DST
        };
        if self.expected.is_some() {
            usage |= vk::ImageUsageFlags::TRANSFER_SRC;
        }
        // Partial repair requires preservation of pixels even when a host occludes the window.
        let info = self
            .surface
            .swapchain_info(&self.gpu, width, height, usage)?
            .clipped(false);
        if !self.sampled {
            let properties = unsafe {
                self.gpu
                    .instance()
                    .handle()
                    .get_physical_device_format_properties(self.gpu.handle(), info.image_format)
            };
            if !properties
                .optimal_tiling_features
                .contains(vk::FormatFeatureFlags::BLIT_DST)
                || !self
                    .gpu
                    .get_format_modifier_properties(info.image_format)?
                    .iter()
                    .any(|m| {
                        m.drm_format_modifier == u64::from(Modifier::Linear)
                            && m.drm_format_modifier_tiling_features
                                .contains(vk::FormatFeatureFlags::BLIT_SRC)
                    })
            {
                return Err("Vulkan presentation requires linear BGRA8 blit source and optimal blit destination".into());
            }
        }
        if info.image_extent.width != width || info.image_extent.height != height {
            return Err("unsupported nested extent".into());
        }
        // EGL and Vulkan queries are only an upper bound. GBM can still
        // reject a layout at a particular size. Never silently use implicit.
        let mut selected = None;
        for index in 0..self.modifiers.len() {
            let modifier = self.modifiers[index];
            match super::modifiers::allocate_stage(
                &self.gbm,
                &mut self.renderer,
                info.image_extent,
                modifier,
            ) {
                Ok(stage) => {
                    selected = Some(stage);
                    break;
                }
                Err(error) => eprintln!(
                    "Rejected internal ARGB8888 modifier {:#018x}: {error}",
                    u64::from(modifier)
                ),
            }
        }
        let stage = selected.ok_or("no usable shared composition layout")?;
        let source = self.import_stage(&stage, info.image_format, info.image_extent)?;
        let device = &self.device.0;
        let api = khr::swapchain::Device::new(self.gpu.instance().handle(), device);
        let capacity = if let Some(expected) = &mut self.expected {
            let bytes = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or("readback too large")?;
            expected.resize(bytes, 0);
            bytes
        } else {
            0
        };
        let capacity = if self.sampled {
            capacity
                .checked_add(super::quad::TEXTURE_STRIDE * SampledScene::LAYER_LIMIT)
                .ok_or("sample instance overflow")?
        } else {
            capacity.max(4)
        };
        let frames = if self.expected.is_some() {
            Frames::for_readback(&self.gpu, device, self.family, capacity)?
        } else {
            Frames::new(&self.gpu, device, self.family, capacity)?
        };
        let old = self
            .output
            .as_ref()
            .map_or(vk::SwapchainKHR::null(), |o| o.chain);
        let mut output = Output {
            device: device.clone(),
            source,
            shm: None,
            layer_stamps: Vec::new(),
            client_pixels: [0; 2],
            client_upload: Default::default(),
            stage,
            size,
            frames,
            images: vec![],
            views: vec![],
            presented: vec![],
            producers: Vec::new(),
            recreate: false,
            ages: Vec::new(),
            history: DamageHistory::default(),
            chain: unsafe { api.create_swapchain(&info.old_swapchain(old), None)? },
            api,
        };
        unsafe {
            output.images = output.api.get_swapchain_images(output.chain)?;
            let semaphore = || device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None);
            for &image in &output.images {
                if self.sampled {
                    output.views.push(
                        device.create_image_view(
                            &vk::ImageViewCreateInfo::default()
                                .image(image)
                                .format(info.image_format)
                                .view_type(vk::ImageViewType::TYPE_2D)
                                .subresource_range(super::sampled_present::COLOR),
                            None,
                        )?,
                    );
                }
                output.presented.push(semaphore()?);
                output.ages.push(None);
            }
        }
        // A replacement swapchain may need to replay a frame already drawn by GLES.
        // Keep the imported image paired with its allocation across same-size rebuilds.
        if let Some(old) = self.output.as_mut().filter(|old| old.size == size) {
            std::mem::swap(&mut old.stage, &mut output.stage);
            std::mem::swap(&mut old.source, &mut output.source);
        }
        self.output = Some(output);
        Ok(())
    }

    pub fn bind(
        &mut self,
        size: Size<i32, Physical>,
    ) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Error> {
        if self
            .output
            .as_ref()
            .is_none_or(|o| o.size != size || o.recreate)
        {
            self.resize(size)?;
        }
        let fb = self
            .renderer
            .bind(&mut self.output.as_mut().unwrap().stage)?;
        Ok((&mut self.renderer, fb))
    }

    pub(crate) fn client_upload(&self) -> crate::shell_ui::raster_texture::Upload {
        self.output
            .as_ref()
            .map(|o| o.client_upload)
            .unwrap_or_default()
    }

    pub(crate) fn client_pixels(&self) -> [i64; 2] {
        self.output.as_ref().map_or([0; 2], |o| o.client_pixels)
    }

    pub(crate) fn client_active(&self) -> bool {
        self.client_active
    }

    pub fn submit(&mut self, dirty: &[Region]) -> Result<(), Error> {
        // A client frame replaced the whole swapchain image. Never trust
        // desktop damage from before it, even when returning to a lock layer.
        let full = [Region::from_size(self.output.as_ref().unwrap().size)];
        let dirty = if std::mem::take(&mut self.client_active) {
            // The last direct draw retired synchronously. Don't strand a
            // fullscreen upload ring on the desktop after the client exits.
            let output = self.output.as_mut().unwrap();
            output.shm = None;
            output.layer_stamps.clear();
            &full[..]
        } else {
            dirty
        };
        match self.present_once(dirty, None) {
            Err(error)
                if error.downcast_ref::<vk::Result>()
                    == Some(&vk::Result::ERROR_OUT_OF_DATE_KHR) =>
            {
                // Retry only once. The new image has no history and receives a full repair.
                self.resize(self.output.as_ref().unwrap().size)?;
                self.present_once(dirty, None)
            }
            result => result,
        }
    }

    // Import only with the exact committed attachment's acquire fence.
    // Import failure leaves the fallback scene intact.
    fn import_prime(
        &self,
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
            &self.gpu,
            &self.device.0,
            self.family,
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

    pub(crate) fn present_client(
        &mut self,
        scene: &SampledScene,
        size: Size<i32, Physical>,
    ) -> Result<bool, Error> {
        if !self.sampled
            || self.expected.is_some()
            || self.size() != size
            || scene.output_size != size
        {
            return Ok(false);
        }
        if self
            .output
            .as_ref()
            .is_none_or(|o| o.recreate || o.size != size)
        {
            self.resize(size)?;
        }
        let mut sources = Vec::new();
        let mut acquires = Vec::new();
        let mut allocations = Vec::new();
        let prime_count = scene.layers.len() - scene.staged().count();
        for layer in &scene.layers {
            let Some(layout) = &layer.prime else { continue };
            if prime_count > 1 {
                // Two views of one allocation would acquire ownership twice.
                // Keep aliases on the existing synchronized fallback instead.
                use std::os::unix::fs::MetadataExt;
                let Some(meta) = layout
                    .handles()
                    .next()
                    .and_then(|fd| File::from(fd.try_clone_to_owned().ok()?).metadata().ok())
                else {
                    return Ok(false);
                };
                let key = (meta.dev(), meta.ino());
                if allocations.contains(&key) {
                    return Ok(false);
                }
                allocations.push(key);
            }
            let Some((source, fd)) = self.import_prime(&layer.buffer, layout, layer.filtered())?
            else {
                return Ok(false);
            };
            sources.push(source);
            acquires.push(fd);
        }
        let draw = ClientDraw {
            scene,
            sources: &sources,
            acquires,
        };
        if prime_count == scene.layers.len() {
            return self.finish_client(draw);
        }
        let limit = self.gpu.limits().max_image_dimension2_d;
        let Some(bytes) = upload_budget(scene.staged().map(|l| l.raster.into()), limit) else {
            return Ok(false);
        };
        let output = self.output.as_mut().unwrap();
        if output
            .shm
            .as_ref()
            .is_none_or(|upload| !upload.matches(scene))
        {
            // The previous submissions have retired. Preserve only textures
            // which still have an exact match in the new visible stack. Drop
            // the old ring and all other images before replacing them.
            let mut saved: Vec<_> = scene.staged().map(|_| None).collect();
            if let Some(old) = output.shm.take() {
                for texture in old.textures {
                    if let Some(previous) = texture.previous
                        && let Some(stamp) = output.layer_stamps.get(previous)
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
                        None => (
                            None,
                            super::texture::Source::new(&self.gpu, &self.device.0, extent)?,
                        ),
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
                        &self.gpu,
                        &self.device.0,
                        self.family,
                        // PRIME siblings can enter without reallocating SHM images.
                        bytes + super::quad::TEXTURE_STRIDE * SampledScene::LAYER_LIMIT,
                    )?,
                    textures,
                })
            };
            match allocate() {
                Ok(upload) => output.shm = Some(upload),
                Err(error)
                    if error.downcast_ref::<vk::Result>()
                        != Some(&vk::Result::ERROR_DEVICE_LOST) =>
                {
                    eprintln!("Vulkan SHM staging unavailable, using GLES: {error}");
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        self.finish_client(draw)
    }

    fn finish_client(&mut self, client: ClientDraw<'_>) -> Result<bool, Error> {
        let scene = client.scene;
        // Compare only successful presentations on this exact output.
        let full = Region::from_size(scene.output_size);
        let (changed, next) = scene.changes(&self.output.as_ref().unwrap().layer_stamps, full);
        let result = self.present_once(changed.as_slice(), Some(client));
        if let Err(error) = result {
            if error.is::<InvalidShm>() {
                return Ok(false);
            }
            if error.downcast_ref::<vk::Result>() == Some(&vk::Result::ERROR_OUT_OF_DATE_KHR) {
                self.output.as_mut().unwrap().recreate = true;
                return Ok(false);
            }
            return Err(error);
        }
        let output = self.output.as_mut().unwrap();
        if scene.staged().next().is_none() {
            output.shm = None;
        } else if let Some(upload) = output.shm.as_mut() {
            let indices = scene
                .layers
                .iter()
                .enumerate()
                .filter_map(|(i, layer)| layer.prime.is_none().then_some(i));
            for (texture, index) in upload.textures.iter_mut().zip(indices) {
                texture.previous = Some(index);
            }
        }
        output.layer_stamps = next;
        if !self.client_active {
            eprintln!("Vulkan sampled fullscreen client without GLES composition");
            self.client_active = true;
        }
        Ok(true)
    }

    fn present_once(
        &mut self,
        dirty: &[Region],
        client: Option<ClientDraw<'_>>,
    ) -> Result<(), Error> {
        let output = self.output.as_mut().unwrap();
        let device = &self.device.0;
        output.client_upload = Default::default();
        let (client, acquires, slot) = match client {
            Some(draw) if draw.scene.staged().next().is_none() => (
                Some(draw.layers(&[])?),
                draw.acquires,
                output.frames.begin()?,
            ),
            Some(draw) => {
                let scene = draw.scene;
                let upload = output.shm.as_mut().ok_or(InvalidShm)?;
                // Swapping two equal-sized children does not change the
                // allocation layout. Keep each texture with its own texels.
                for (i, layer) in scene.staged().enumerate() {
                    if let Some(j) = upload.textures.iter().position(|texture| {
                        texture
                            .previous
                            .and_then(|p| output.layer_stamps.get(p))
                            .is_some_and(|stamp| stamp.same_pixels(layer))
                    }) && i != j
                    {
                        upload.textures.swap(i, j);
                    }
                }
                let slot = upload.frames.begin()?;
                let pixels = slot.mapped()?;
                // Copy all changed layers before acquiring WSI. A bad pool,
                // stale attachment or unsupported format rejects the entire
                // client draw without sampling any previous layer contents.
                for (i, (layer, texture)) in scene.staged().zip(&mut upload.textures).enumerate() {
                    if !texture.source.select_filter(&self.gpu, layer.filtered())? {
                        eprintln!("Vulkan SHM format lacks linear filtering, using GLES");
                        return Err(InvalidShm.into());
                    }
                    texture.sample = super::sampled_present::layer_sample(layer);
                    texture.upload = if let Some(stamp) =
                        texture.previous.and_then(|i| output.layer_stamps.get(i))
                    {
                        stamp.upload_region(layer)
                    } else {
                        Some(smithay::utils::Rectangle::from_size(layer.raster))
                    };
                    let Some(region) = texture.upload else {
                        continue;
                    };
                    let packed = smithay::wayland::shm::with_buffer_contents(
                        &layer.buffer,
                        |pool, len, info| {
                            use smithay::reexports::wayland_server::protocol::wl_shm::Format;
                            if !(info.format == Format::Xrgb8888
                                || ((scene.layers[0].prime.is_some() || i != 0)
                                    && info.format == Format::Argb8888))
                                || (info.width, info.height) != layer.raster.into()
                            {
                                return None;
                            }
                            let target = &mut pixels[texture.range.clone()];
                            unsafe { super::upload::pack_region(pool, len, info, region, target) }
                                .ok()
                        },
                    );
                    let Ok(Some(bytes)) = packed else {
                        return Err(InvalidShm.into());
                    };
                    output.client_upload.calls += 1;
                    output.client_upload.bytes += bytes;
                }
                (Some(draw.layers(&upload.textures)?), draw.acquires, slot)
            }
            None => {
                let mut target = self.renderer.bind(&mut output.stage)?;
                let sync = self
                    .renderer
                    .render(&mut target, output.size, Transform::Flipped180)?
                    .finish()?;
                let fd = sync.export();
                if fd.is_none() {
                    sync.wait()?;
                }
                (None, fd.into_iter().collect(), output.frames.begin()?)
            }
        };
        let cmd = slot.cmd;
        let mut waits = vec![
            vk::SemaphoreSubmitInfo::default()
                .semaphore(slot.acquired)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
        ];
        // The imported fence protects the stage or the client. WSI separately
        // protects the acquired destination image.
        unsafe {
            // Each attachment must wait on its own committed acquire point.
            // All waits retire at slot.wait before these semaphores are reused.
            for (i, fd) in acquires.into_iter().enumerate() {
                if i == output.producers.len() {
                    output
                        .producers
                        .push(device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?);
                }
                let api =
                    khr::external_semaphore_fd::Device::new(self.gpu.instance().handle(), device);
                api.import_semaphore_fd(
                    &vk::ImportSemaphoreFdInfoKHR::default()
                        .semaphore(output.producers[i])
                        .flags(vk::SemaphoreImportFlags::TEMPORARY)
                        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
                        .fd(fd.as_raw_fd()),
                )?;
                let _ = fd.into_raw_fd();
                waits.push(
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(output.producers[i])
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
                );
            }
            let (index, suboptimal) = output.api.acquire_next_image(
                output.chain,
                3_000_000_000,
                slot.acquired,
                vk::Fence::null(),
            )?;
            let age = output.ages[index as usize];
            let mut changed = DamageSet::default();
            for &rect in dirty {
                changed.add(rect);
            }
            let repair = output
                .history
                .repair(&changed, age, Region::from_size(output.size));
            if client.is_some() {
                output.client_pixels = [changed.pixels(), repair.pixels()];
            }
            let image = output.images[index as usize];
            let done = output.presented[index as usize];
            let layer = vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1);
            let h = output.size.h;
            let mut end = match &output.source {
                Transfer::Sampled(source) => source.record(
                    device,
                    slot,
                    super::sampled_present::Destination::Swapchain(image),
                    output.views[index as usize],
                    client.as_deref(),
                    age.is_some(),
                    repair.as_slice(),
                )?,
                Transfer::Blit(source) => {
                    let [acquire, release] =
                        source.ownership(self.family, super::dmabuf::ImageUse::BlitSource);
                    let dest = vk::ImageMemoryBarrier2::default()
                        .image(image)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .subresource_range(acquire.subresource_range);
                    let begin = dest
                        .old_layout(if age.is_some() {
                            vk::ImageLayout::PRESENT_SRC_KHR
                        } else {
                            vk::ImageLayout::UNDEFINED
                        })
                        .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .dst_stage_mask(vk::PipelineStageFlags2::BLIT)
                        .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE);
                    device.cmd_pipeline_barrier2(
                        cmd,
                        &vk::DependencyInfo::default().image_memory_barriers(&[acquire, begin]),
                    );
                    let offset = |x, y, z| vk::Offset3D { x, y, z };
                    // GLES stores the bottom row first. Damage is already in top-left physical coordinates.
                    let regions: Vec<_> = repair
                        .as_slice()
                        .iter()
                        .map(|r| {
                            let (x, y) = (r.loc.x, r.loc.y);
                            let (right, bottom) = (x + r.size.w, y + r.size.h);
                            vk::ImageBlit::default()
                                .src_subresource(layer)
                                .dst_subresource(layer)
                                .src_offsets([offset(x, h - y, 0), offset(right, h - bottom, 1)])
                                .dst_offsets([offset(x, y, 0), offset(right, bottom, 1)])
                        })
                        .collect();
                    if !regions.is_empty() {
                        device.cmd_blit_image(
                            cmd,
                            source.image,
                            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                            image,
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                            &regions,
                            vk::Filter::NEAREST,
                        );
                    }
                    device.cmd_pipeline_barrier2(
                        cmd,
                        &vk::DependencyInfo::default().image_memory_barriers(&[release]),
                    );
                    dest.old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                        .src_stage_mask(vk::PipelineStageFlags2::BLIT)
                        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                }
            };
            if self.expected.is_some() {
                let read = end
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ);
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&[read]),
                );
                let copy = vk::BufferImageCopy::default()
                    .image_subresource(layer)
                    .image_extent(vk::Extent3D {
                        width: output.size.w as u32,
                        height: h as u32,
                        depth: 1,
                    });
                device.cmd_copy_image_to_buffer(
                    cmd,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    slot.staging,
                    &[copy],
                );
                let host = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COPY)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::HOST)
                    .dst_access_mask(vk::AccessFlags2::HOST_READ);
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().memory_barriers(&[host]),
                );
                end = end
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_stage_mask(vk::PipelineStageFlags2::COPY)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_READ);
                if repair.pixels() < i64::from(output.size.w) * i64::from(h) {
                    self.partial_checks += 1;
                }
            }
            device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[end]),
            );
            let signal = vk::SemaphoreSubmitInfo::default()
                .semaphore(done)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
            let queue = device.get_device_queue(self.family, 0);
            slot.submit(device, queue, &waits, &[signal])?;
            self.surface.host.window().pre_present_notify();
            let presented = output.api.queue_present(
                queue,
                &vk::PresentInfoKHR::default()
                    .wait_semaphores(&[done])
                    .swapchains(&[output.chain])
                    .image_indices(&[index]),
            );
            // Keep the sampled attachment and all imported views until reads retire.
            slot.wait(device)?;
            if let Some(expected) = &self.expected {
                let actual = slot
                    .readback(device)?
                    .get(..expected.len())
                    .ok_or("incomplete swapchain readback")?;
                if let Some((i, (got, want))) = actual
                    .chunks_exact(4)
                    .zip(expected.chunks_exact(4))
                    .enumerate()
                    .find(|(_, (got, want))| got != want)
                {
                    let width = output.size.w as usize;
                    return Err(format!(
                        "bridge pixel ({}, {}) got {got:?}, expected {want:?}",
                        i % width,
                        i / width
                    )
                    .into());
                }
            }
            output.recreate = presented? || suboptimal;
            for age in output.ages.iter_mut().flatten() {
                *age = age.saturating_add(1);
            }
            output.ages[index as usize] = Some(1);
            output.history.presented(changed);
        }
        Ok(())
    }
}

pub(super) fn verify(sampled: bool) -> Result<(), Error> {
    let instance = nested::instance()?;
    let surface = nested::Surface::new(&instance)?;
    let mut presenter = Presentation::create(&instance, surface, true, sampled)?;
    let size = presenter.size();
    let selected = presenter.output.as_ref().unwrap().stage.format().modifier;
    verify_frames(&mut presenter, 0)?;
    if std::env::var("STRATA_TEST_BRIDGE_RESIZE").as_deref() == Ok("1") {
        verify_resizes(&mut presenter, size)?;
    }
    // Stage-only probes exercise layouts which are not the normal preference.
    // Do not put a fallback in this loop: each reported layout must really run.
    for modifier in presenter.modifiers.clone() {
        if modifier == selected {
            continue;
        }
        let extent = vk::Extent2D {
            width: size.w as u32,
            height: size.h as u32,
        };
        let stage = match super::modifiers::allocate_stage(
            &presenter.gbm,
            &mut presenter.renderer,
            extent,
            modifier,
        ) {
            Ok(stage) => stage,
            Err(error) => {
                eprintln!(
                    "Skipped unallocatable ARGB8888 modifier {:#018x}: {error}",
                    u64::from(modifier)
                );
                continue;
            }
        };
        let source = presenter.import_stage(&stage, vk::Format::B8G8R8A8_UNORM, extent)?;
        // Every verified frame waits for its command fence. The swapchain can
        // still be presenting, but has no outstanding reads of this stage.
        let output = presenter.output.as_mut().unwrap();
        output.source = source;
        output.stage = stage;
        presenter.modifiers = vec![modifier];
        verify_frames(&mut presenter, 0)?;
    }
    Ok(())
}

fn verify_resizes(
    presenter: &mut Presentation,
    original: Size<i32, Physical>,
) -> Result<(), Error> {
    // Swapping width and height has the same byte count but a different pitch.
    let sizes = [(397, 257), (257, 397), (641, 243), (original.w, original.h)];
    let mut floors = [usize::MAX; 6];
    let mut high = 0;
    for (cycle, floor) in floors.iter_mut().enumerate() {
        for (index, (w, h)) in sizes.into_iter().enumerate() {
            presenter.surface.request_test_size(w as u32, h as u32)?;
            let epoch = cycle * sizes.len() + index + 1;
            verify_frames(presenter, epoch as u8 * 9)?;
            if presenter.output.as_ref().unwrap().size != (w, h).into() {
                return Err("bridge did not replace its output after resizing".into());
            }
            // Only count this test process's descriptors, without following links.
            let count =
                std::fs::read_dir("/proc/self/fd")?.try_fold(0, |n, entry| entry.map(|_| n + 1))?;
            *floor = (*floor).min(count);
            if cycle > 0 {
                high = high.max(count);
            }
        }
    }
    // As in the client churn check, discard a warm-up cycle and flag
    // persistent growth rather than a particular driver's descriptor count.
    let warm = &floors[1..];
    if warm.windows(2).all(|pair| pair[1] > pair[0]) {
        return Err(format!("bridge descriptors grew each resize cycle: {warm:?}").into());
    }
    eprintln!(
        "Verified {} bridge resizes ({}), descriptors after warm-up: {} to {high}",
        sizes.len() * floors.len(),
        if presenter.sampled { "sampled" } else { "blit" },
        warm.iter().min().unwrap(),
    );
    Ok(())
}

fn verify_frames(presenter: &mut Presentation, green: u8) -> Result<(), Error> {
    presenter.partial_checks = 0;
    let sampled = presenter.sampled;
    let stage = &presenter.output.as_ref().unwrap().stage;
    eprintln!(
        "Checking ARGB8888 stage {:#018x} ({} planes)",
        u64::from(stage.format().modifier),
        stage.num_planes()
    );
    let size = presenter.size();
    if size.w < 180 || size.h < 100 {
        return Err("bridge test surface too small".into());
    }
    for i in 0..12 {
        // Exercise retained stage contents across a same-size swapchain replacement.
        if i == 6 {
            presenter.output.as_mut().unwrap().recreate = true;
        }
        let rect = if i == 0 {
            Region::from_size(size)
        } else if i == 11 {
            Region::new((size.w - 11, size.h - 9).into(), (11, 9).into())
        } else {
            Region::new((i * 13, 5 + i * 6).into(), (11, 9).into())
        };
        // Translucent red would turn opaque purple if the stage were blended
        // onto blue rather than replacing it. Repeat after recreation.
        let rgba = match i {
            0 => [0u8, green, 255, 255],
            1 | 7 => [128, 0, 0, 128],
            _ => [255, 0, 0, 255],
        };
        {
            let (renderer, mut fb) = presenter.bind(size)?;
            let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
            frame.clear(rgba.map(|c| f32::from(c) / 255.).into(), &[rect])?;
            drop(frame.finish()?);
        }
        let expected = presenter.expected.as_mut().unwrap();
        for y in rect.loc.y..rect.loc.y + rect.size.h {
            for x in rect.loc.x..rect.loc.x + rect.size.w {
                let offset = ((y * size.w + x) * 4) as usize;
                expected[offset..offset + 4].copy_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
            }
        }
        presenter.submit(&[rect])?;
    }
    if presenter.partial_checks == 0 {
        return Err("no partial swapchain repairs observed".into());
    }
    eprintln!(
        "Verified 12 {} bridge frames including {} partial repairs",
        if sampled { "sampled" } else { "blit" },
        presenter.partial_checks
    );
    Ok(())
}
