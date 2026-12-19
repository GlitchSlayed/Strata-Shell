//! Nested Vulkan WSI with a shared GLES composition image during renderer migration.
use super::client::{ClientCache, ClientDraw, InvalidShm};
use super::sampled_present::COLOR_BYTES;
use super::{
    Error, LogicalDevice, PhysicalDevice, dmabuf::Imported, frames::Frames, khr, nested,
    open_device, vk,
};
use crate::{
    client_scene::SampledScene,
    output_color::OutputColor,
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
use std::fs::File;

mod foreground;
use super::foreground::Foreground;

// Field order keeps the physical device's instance alive through device and surface destruction.
pub(crate) struct Presentation {
    output: Option<Output>,
    foreground: Option<Foreground>,
    expected: Option<Vec<u8>>,
    partial_checks: usize,
    sampled: bool,
    modifiers: Vec<Modifier>,
    client_active: bool,
    client_indicator: Option<Region>,
    lock_wait: Option<khr::present_wait::Device>,
    lock_id: u64,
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

struct Output {
    device: Device,
    api: khr::swapchain::Device,
    chain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    presented: Vec<vk::Semaphore>,
    frames: Frames,
    source: Transfer,
    clients: ClientCache,
    client_pixels: [i64; 2],
    presented_color: Option<OutputColor>,
    views: Vec<vk::ImageView>,
    stage: Dmabuf,
    stage_current: bool,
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
            self.api.destroy_swapchain(self.chain, None);
        }
    }
}

impl Presentation {
    pub(crate) fn sampled(&self) -> bool {
        self.sampled
    }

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
        // Sampled readback also exercises the live lock presentation barrier.
        let confirm_lock = !verify || sampled;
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
                let probe = if !confirm_lock {
                    super::Probe::LinuxInterop
                } else {
                    super::Probe::LiveNested
                };
                let (device, family) = open_device(&gpu, Some(&surface), probe)?;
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
                        foreground: None,
                        partial_checks: 0,
                        sampled,
                        modifiers,
                        client_active: false,
                        client_indicator: None,
                        lock_wait: confirm_lock.then(|| {
                            khr::present_wait::Device::new(gpu.instance().handle(), &device.0)
                        }),
                        lock_id: 0,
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
        let mut info = self
            .surface
            .swapchain_info(&self.gpu, width, height, usage)?
            .clipped(false);
        if self.lock_wait.is_some() {
            let mode = self.surface.live_mode(&self.gpu)?;
            info = info.present_mode(mode);
            eprintln!("Nested Vulkan WSI: {mode:?}, confirmed lock transitions");
        }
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
                .checked_add(
                    super::quad::TEXTURE_STRIDE * SampledScene::INSTANCE_LIMIT + COLOR_BYTES,
                )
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
            clients: ClientCache::default(),
            client_pixels: [0; 2],
            presented_color: None,
            stage,
            stage_current: false,
            size,
            frames,
            images: vec![],
            views: vec![],
            presented: vec![],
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
            output.stage_current = old.stage_current;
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
            .map(|o| o.clients.upload)
            .unwrap_or_default()
    }

    pub(crate) fn client_pixels(&self) -> [i64; 2] {
        self.output.as_ref().map_or([0; 2], |o| o.client_pixels)
    }

    pub(crate) fn preferred_imports(
        &mut self,
        device: libc::dev_t,
    ) -> smithay::backend::allocator::format::FormatSet {
        if self.sampled {
            return super::modifiers::client_formats(
                &self.gpu,
                &self.device.0,
                &mut self.renderer,
                device,
            );
        }
        Default::default()
    }

    /// This single GLES DMA-BUF is retained between presents. It has no
    /// EGL window age. Never carry its contents across a new allocation or
    /// a client frame that bypassed the stage.
    pub(crate) fn retains_composition(&self, size: Size<i32, Physical>) -> bool {
        self.output
            .as_ref()
            .is_some_and(|output| output.size == size && output.stage_current)
    }

    pub(crate) fn client_unchanged(&self, scene: &SampledScene, color: OutputColor) -> bool {
        self.client_active && self.size() == scene.output_size && self.output.as_ref().is_some_and(|output| {
            !output.recreate && output.size == scene.output_size
                && output.presented_color == color.active().then_some(color)
                && output.clients.unchanged(scene)
        })
    }

    pub(crate) fn client_active(&self) -> bool {
        self.client_active
    }

    pub fn submit(&mut self, dirty: &[Region], color: Option<OutputColor>) -> Result<(), Error> {
        self.foreground = None;
        self.submit_stage(dirty, false, color)
    }

    pub(crate) fn submit_sprites(
        &mut self,
        dirty: &[Region],
        color: Option<OutputColor>,
    ) -> Result<(), Error> {
        if self.foreground.as_ref().is_none_or(|f| f.submitted) {
            return Err("no fresh foreground batch".into());
        }
        self.submit_stage(dirty, false, color)?;
        self.foreground.as_mut().unwrap().submitted = true;
        Ok(())
    }

    pub(crate) fn submit_lock(
        &mut self,
        dirty: &[Region],
        color: Option<OutputColor>,
    ) -> Result<(), Error> {
        self.foreground = None;
        self.submit_stage(dirty, true, color)
    }

    fn submit_stage(
        &mut self,
        dirty: &[Region],
        confirm: bool,
        color: Option<OutputColor>,
    ) -> Result<(), Error> {
        // A client frame replaced the whole swapchain image. Never trust
        // desktop damage from before it, even when returning to a lock layer.
        let full = [Region::from_size(self.output.as_ref().unwrap().size)];
        self.client_indicator = None;
        let dirty = if std::mem::take(&mut self.client_active) {
            // The last direct draw retired synchronously. Don't strand a
            // fullscreen upload ring on the desktop after the client exits.
            let output = self.output.as_mut().unwrap();
            output.clients = ClientCache::default();
            &full[..]
        } else {
            dirty
        };
        match self.present_once(dirty, None, confirm, color) {
            Err(error)
                if error.downcast_ref::<vk::Result>()
                    == Some(&vk::Result::ERROR_OUT_OF_DATE_KHR) =>
            {
                // Retry only once. The new image has no history and receives a full repair.
                self.resize(self.output.as_ref().unwrap().size)?;
                self.present_once(dirty, None, confirm, color)
            }
            result => result,
        }
    }

    pub(crate) fn present_client(
        &mut self,
        scene: &SampledScene,
        indicator: Option<Region>,
        size: Size<i32, Physical>,
        color: Option<OutputColor>,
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
        let output = self.output.as_mut().unwrap();
        let Some(client) = output
            .clients
            .prepare(&self.gpu, &self.device.0, self.family, scene)?
        else {
            return Ok(false);
        };
        let (mut changed, next) = output.clients.changes(scene);
        for area in self.client_indicator.into_iter().chain(indicator) {
            if let Some(visible) = area.intersection(Region::from_size(size)) {
                changed.add(visible);
            }
        }
        if indicator.is_none() {
            self.foreground = None;
        } else if self.foreground.as_ref().is_none_or(|state| state.submitted) {
            return Ok(false);
        }
        let result = self.present_once(changed.as_slice(), Some(client), false, color);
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
        output.clients.presented(scene, next);
        self.client_indicator = indicator;
        if let Some(state) = &mut self.foreground {
            state.submitted = true;
        }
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
        confirm: bool,
        color: Option<OutputColor>,
    ) -> Result<(), Error> {
        let output = self.output.as_mut().unwrap();
        let device = &self.device.0;
        let mut client = client;
        let mut atlas = None;
        let (client, acquires, slot) = match client.as_mut() {
            Some(draw) => {
                let acquires = std::mem::take(&mut draw.acquires);
                let (layers, slot) = output.clients.stage(&self.gpu, draw, &mut output.frames)?;
                if let Some(state) = &mut self.foreground {
                    // The client slot owns the command and fence. Sprite bytes
                    // live in a separate buffer until slot.wait below returns.
                    let (sprites, batch) = state.begin(true)?;
                    sprites.flush(device)?;
                    atlas = Some((batch, sprites.staging));
                }
                (Some(layers), acquires, slot)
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
                let slot = if let Some(state) = &mut self.foreground {
                    if confirm || state.submitted {
                        return Err("unexpected foreground at presentation".into());
                    }
                    let (slot, batch) = state.begin(false)?;
                    atlas = Some((batch, slot.staging));
                    slot
                } else {
                    output.frames.begin()?
                };
                (None, fd.into_iter().collect(), slot)
            }
        };
        let cmd = slot.cmd;
        let mut waits = vec![
            vk::SemaphoreSubmitInfo::default()
                .semaphore(slot.acquired)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
        ];
        waits.extend(slot.producer_waits(&self.gpu, device, acquires)?);
        unsafe {
            let (index, suboptimal) = output.api.acquire_next_image(
                output.chain,
                3_000_000_000,
                slot.acquired,
                vk::Fence::null(),
            )?;
            let age = output.ages[index as usize];
            let mut changed = DamageSet::default();
            // A display adjustment changes even untouched client texels.
            // Include the full output in history until every aged image has caught up.
            if output.presented_color != color {
                changed.add(Region::from_size(output.size));
            } else {
                for &rect in dirty {
                    changed.add(rect);
                }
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
                    atlas,
                    color,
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
            let semaphores = [done];
            let chains = [output.chain];
            let indices = [index];
            let mut info = vk::PresentInfoKHR::default()
                .wait_semaphores(&semaphores)
                .swapchains(&chains)
                .image_indices(&indices);
            let ids;
            let mut identify;
            if confirm {
                self.lock_id = self
                    .lock_id
                    .checked_add(1)
                    .ok_or("presentation ID exhausted")?;
                ids = [self.lock_id];
                identify = vk::PresentIdKHR::default().present_ids(&ids);
                info = info.push_next(&mut identify);
            }
            let presented = output.api.queue_present(queue, &info);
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
            if confirm {
                // GPU submission alone does not establish that the host
                // presented the replacement image. Never confirm on timeout.
                self.lock_wait
                    .as_ref()
                    .ok_or("missing lock presentation support")?
                    .wait_for_present(output.chain, self.lock_id, 2_000_000_000)?;
            }
            for age in output.ages.iter_mut().flatten() {
                *age = age.saturating_add(1);
            }
            output.ages[index as usize] = Some(1);
            output.history.presented(changed);
            output.presented_color = color;
            output.stage_current = client.is_none();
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
    if sampled {
        foreground::verify(&mut presenter)?;
    }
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
        output.stage_current = false;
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
        if presenter.retains_composition(size) != (i != 0) {
            return Err(format!("unexpected retained composition before bridge frame {i}").into());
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
        presenter.submit(&[rect], None)?;
        if !presenter.retains_composition(size)
            || presenter.retains_composition((size.w + 1, size.h).into())
        {
            return Err("bridge stage validity did not track the submitted extent".into());
        }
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
