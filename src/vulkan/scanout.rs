//! Render to a pair of explicitly laid-out PRIME images. This is deliberately
//! independent of WSI; the caller owns scanout retirement and buffer ages.
use super::{
    Error, PhysicalDevice,
    dmabuf::Imported,
    foreground::Foreground,
    frames::{Frames, Slot},
    quad::TEXTURE_STRIDE,
    sampled_present::{COLOR, Client, Destination, Sampled},
    vk,
};
use crate::{
    output_color::OutputColor,
    output_damage::{DamageHistory, Region},
};
use smithay::{
    backend::{
        allocator::{
            Buffer, Fourcc, Modifier,
            dmabuf::{AsDmabuf, Dmabuf},
            gbm::{GbmBuffer, GbmDevice},
        },
        egl::{EGLContext, EGLDisplay},
        renderer::{
            Bind, Frame, Renderer,
            gles::{GlesRenderer, GlesTarget},
        },
    },
    reexports::ash::Device,
    utils::Transform,
};
use std::{fs::File, os::fd::OwnedFd};

mod client;
#[cfg(test)]
mod client_test;
#[cfg(test)]
pub(super) use client_test::verify_client;

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;

struct Target {
    device: Device,
    image: Imported,
    view: vk::ImageView,
}
impl Target {
    fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        buffer: Dmabuf,
        extent: vk::Extent2D,
    ) -> Result<Self, Error> {
        if buffer.format().code != Fourcc::Xrgb8888
            || (buffer.width(), buffer.height()) != (extent.width, extent.height)
        {
            return Err("output must be a stage-sized XRGB8888 image".into());
        }
        let image = Imported::new(gpu, device, buffer, vk::ImageUsageFlags::COLOR_ATTACHMENT)?;
        let info = vk::ImageViewCreateInfo::default()
            .image(image.image)
            .format(FORMAT)
            .view_type(vk::ImageViewType::TYPE_2D)
            .subresource_range(COLOR);
        let view = unsafe { device.create_image_view(&info, None)? };
        Ok(Self {
            device: device.clone(),
            image,
            view,
        })
    }

    fn record(
        &self,
        sampled: &Sampled,
        family: u32,
        slot: &mut Slot,
        layers: Option<&[Client<'_>]>,
        atlas: Option<(&super::atlas::Batch, vk::Buffer)>,
        color: Option<OutputColor>,
        preserved: bool,
        repair: &[Region],
    ) -> Result<(), Error> {
        let release = sampled.record(
            &self.device,
            slot,
            Destination::Shared(&self.image, family),
            self.view,
            layers,
            atlas,
            color,
            preserved,
            repair,
        )?;
        unsafe {
            self.device.cmd_pipeline_barrier2(
                slot.cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[release]),
            );
        }
        Ok(())
    }
}
impl Drop for Target {
    fn drop(&mut self) {
        unsafe { self.device.destroy_image_view(self.view, None) }
    }
}

// Frames must retire before any command resources, including on export failure.
struct OutputPair {
    frames: Frames,
    foreground: Option<Foreground>,
    sampled: Sampled,
    targets: [Target; 2],
    family: u32,
}

impl OutputPair {
    fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        stage: Dmabuf,
        [first, second]: [Dmabuf; 2],
    ) -> Result<Self, Error> {
        let extent = vk::Extent2D {
            width: stage.width(),
            height: stage.height(),
        };
        let targets = [
            Target::new(gpu, device, first, extent)?,
            Target::new(gpu, device, second, extent)?,
        ];
        let sampled = Sampled::new(gpu, device, family, stage, FORMAT, extent)?;
        let frames = Frames::new(
            gpu,
            device,
            family,
            TEXTURE_STRIDE * crate::client_scene::SampledScene::INSTANCE_LIMIT
                + super::sampled_present::COLOR_BYTES,
        )?;
        Ok(Self {
            frames,
            foreground: None,
            sampled,
            targets,
            family,
        })
    }

    fn prepare_foreground<'a>(
        foreground: &'a mut Option<Foreground>,
        frames: &mut Frames,
        device: &Device,
        sprites: bool,
    ) -> Result<Option<(&'a super::atlas::Batch, vk::Buffer)>, Error> {
        // The exported sync_file may still be pending when submit returns.
        // Retire the command before dropping or rewriting its atlas storage.
        let atlas = if sprites {
            let state = foreground
                .as_mut()
                .filter(|f| !f.submitted)
                .ok_or("missing fresh native foreground")?;
            let (upload, batch) = state.begin(true)?;
            upload.flush(device)?;
            Some((batch, upload.staging))
        } else {
            if foreground.is_some() {
                frames.retire()?;
                *foreground = None;
            }
            None
        };
        Ok(atlas)
    }

    /// The caller must wait for the returned fence before writing the stage
    /// again or reading the result, and for the replacing flip before reuse.
    fn submit(
        &mut self,
        gpu: &PhysicalDevice,
        device: &Device,
        index: usize,
        preserved: bool,
        repair: &[Region],
        acquire: Option<OwnedFd>,
        sprites: bool,
        color: Option<OutputColor>,
    ) -> Result<Option<OwnedFd>, Error> {
        let atlas =
            Self::prepare_foreground(&mut self.foreground, &mut self.frames, device, sprites)?;
        let target = &self.targets[index];
        let slot = self.frames.begin()?;
        target.record(
            &self.sampled,
            self.family,
            slot,
            None,
            atlas,
            color,
            preserved,
            repair,
        )?;
        let release = slot.submit_external(gpu, device, self.family, acquire)?;
        if let Some(state) = &mut self.foreground {
            state.submitted = true;
        }
        Ok(release)
    }
}

// The stage can be written again only after Vulkan finishes sampling it.
// Its command fence is independent of a sync_file handed to one or more
// CRTCs, and of the much later flip that retires the output slot.
pub(crate) struct NativeOutput {
    clients: super::client::ClientCache,
    client_color: Option<OutputColor>,
    client_indicator: Option<Region>,
    pair: OutputPair,
    stage: Dmabuf,
    slots: [GbmBuffer; 2],
    size: smithay::utils::Size<i32, smithay::utils::Physical>,
    device: super::LogicalDevice,
    gpu: PhysicalDevice,
}

impl NativeOutput {
    pub(crate) fn new(
        path: &std::path::Path,
        renderer: &mut GlesRenderer,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
    ) -> Result<Self, Error> {
        Self::for_primary(super::DrmNode::from_path(path)?, renderer, size)
    }
    fn for_primary(
        primary: super::DrmNode,
        renderer: &mut GlesRenderer,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
    ) -> Result<Self, Error> {
        let instance = super::Instance::new(super::Version::VERSION_1_3, None)?;
        let gpu = PhysicalDevice::enumerate(&instance)?
            .find(|gpu| gpu.primary_node().ok().flatten() == Some(primary))
            .ok_or("no Vulkan GPU matches the selected primary DRM node")?;
        let path = gpu
            .render_node()?
            .and_then(|node| node.dev_path())
            .ok_or("matched GPU has no render node")?;
        let gbm = GbmDevice::new(File::options().read(true).write(true).open(path)?)?;
        let (device, family) = super::open_device(&gpu, None, super::Probe::LinuxInterop)?;
        let device = super::LogicalDevice(device);
        let extent = vk::Extent2D {
            width: size.w.try_into()?,
            height: size.h.try_into()?,
        };
        let slots = allocate_outputs(&gbm, extent)?;
        let mut failures = Vec::new();
        for modifier in super::modifiers::sampled(&gpu, renderer)? {
            let stage = match super::modifiers::allocate_stage(&gbm, renderer, extent, modifier) {
                Ok(stage) => stage,
                Err(e) => {
                    failures.push(format!("{:#018x}: {e}", u64::from(modifier)));
                    continue;
                }
            };
            let pair = OutputPair::new(
                &gpu,
                &device.0,
                family,
                stage.clone(),
                [slots[0].export()?, slots[1].export()?],
            )?;
            let mut output = Self {
                clients: Default::default(),
                client_color: None,
                client_indicator: None,
                pair,
                stage,
                slots,
                size,
                device,
                gpu,
            };
            // Clear the first output before it can become visible, including
            // during a mode preview whose first real scene may be a lock screen.
            output.black(renderer)?;
            return Ok(output);
        }
        Err(format!(
            "no usable EGL stage for native Vulkan: {}",
            failures.join(", ")
        )
        .into())
    }
    pub(crate) fn preferred_imports(
        &self,
        renderer: &mut GlesRenderer,
        device: libc::dev_t,
    ) -> smithay::backend::allocator::format::FormatSet {
        super::modifiers::client_formats(&self.gpu, &self.device.0, renderer, device)
    }

    pub(crate) fn layouts(&self) -> Result<[Dmabuf; 2], Error> {
        Ok([self.slots[0].export()?, self.slots[1].export()?])
    }
    pub(crate) fn name(&self) -> &str {
        self.gpu.name()
    }
    pub(crate) fn bind<'a>(
        &'a mut self,
        renderer: &mut GlesRenderer,
    ) -> Result<GlesTarget<'a>, Error> {
        self.pair.frames.retire()?;
        Ok(renderer.bind(&mut self.stage)?)
    }
    fn black(&mut self, renderer: &mut GlesRenderer) -> Result<(), Error> {
        let size = self.size;
        let whole = Region::from_size(size);
        {
            let mut fb = self.bind(renderer)?;
            let mut pass = renderer.render(&mut fb, size, Transform::Flipped180)?;
            pass.clear([0., 0., 0., 1.].into(), &[whole])?;
            drop(pass.finish()?);
        }
        self.submit(renderer, 0, false, &[whole], false, false, None)?;
        Ok(())
    }
    pub(crate) fn stage_sprites<'a>(
        &mut self,
        pages: impl Iterator<Item = &'a crate::shell_ui::sprites::Page> + Clone,
        alpha: u8,
    ) -> Result<bool, Error> {
        self.pair.frames.retire()?;
        Foreground::stage(
            &mut self.pair.foreground,
            &self.gpu,
            &self.device.0,
            self.pair.family,
            0,
            self.size,
            pages,
            alpha,
        )
    }

    pub(crate) fn submit(
        &mut self,
        renderer: &mut GlesRenderer,
        index: usize,
        preserved: bool,
        repair: &[Region],
        pass_fence: bool,
        sprites: bool,
        color: Option<OutputColor>,
    ) -> Result<Option<OwnedFd>, Error> {
        let mut fb = renderer.bind(&mut self.stage)?;
        let sync = renderer
            .render(&mut fb, self.size, Transform::Flipped180)?
            .finish()?;
        let acquire = sync.export();
        if acquire.is_none() {
            sync.wait()?;
        }
        let release = self.pair.submit(
            &self.gpu,
            &self.device.0,
            index,
            preserved,
            repair,
            acquire,
            sprites,
            color,
        )?;
        if pass_fence {
            return Ok(release);
        }
        super::dmabuf::wait_release(release)?;
        Ok(None)
    }
}

fn allocate_outputs(gbm: &GbmDevice<File>, extent: vk::Extent2D) -> Result<[GbmBuffer; 2], Error> {
    let allocate = || -> Result<_, Error> {
        let bo = gbm.create_buffer_object_with_modifiers::<()>(
            extent.width,
            extent.height,
            Fourcc::Xrgb8888,
            [Modifier::Linear].into_iter(),
        )?;
        let buffer = GbmBuffer::from_bo(bo, false);
        if buffer.format().modifier != Modifier::Linear {
            return Err("Vulkan scanout requires explicit linear slots".into());
        }
        Ok(buffer)
    };
    Ok([allocate()?, allocate()?])
}

fn verify_native(gpu: &PhysicalDevice, renderer: &mut GlesRenderer) -> Result<(), Error> {
    // Identify the physical card by Vulkan metadata alone. This path never
    // opens that card or requests DRM master.
    let Some(primary) = gpu.primary_node()? else {
        println!("  skipped native Vulkan selection: no primary DRM node");
        return Ok(());
    };
    let size = (163, 127).into();
    let mut output = NativeOutput::for_primary(primary, renderer, size)?;
    let layouts = output.layouts()?;
    if layouts
        .iter()
        .any(|b| b.format().modifier != Modifier::Linear || b.format().code != Fourcc::Xrgb8888)
    {
        return Err("unexpected scanout format".into());
    }
    let whole = Region::from_size(size);
    let check = |buffer: &GbmBuffer, rgb: [u8; 3]| -> Result<(), Error> {
        let matches = buffer.map(0, 0, size.w as u32, size.h as u32, |map| {
            (0..size.h as usize).all(|y| {
                (0..size.w as usize).all(|x| {
                    let index = y * map.stride() as usize + 4 * x;
                    map.buffer()[index..index + 3] == rgb
                })
            })
        })?;
        if !matches {
            return Err("native Vulkan output initialization or handoff mismatch".into());
        }
        Ok(())
    };
    check(&output.slots[0], [0; 3])?;
    for i in 0..12 {
        let index = (i + 1) % 2;
        let value = (i * 17 + 3) as u8;
        {
            let mut fb = output.bind(renderer)?;
            let mut pass = renderer.render(&mut fb, size, Transform::Flipped180)?;
            pass.clear([f32::from(value) / 255., 1., 0., 1.].into(), &[whole])?;
            drop(pass.finish()?);
        }
        let release = output.submit(renderer, index, i >= 2, &[whole], i % 3 != 0, false, None)?;
        super::dmabuf::wait_release(release)?;
        check(&output.slots[index], [0, 255, value])?;
    }
    // Both slots must lose the foreground, including the older slot that
    // receives only a partial repair after the first ordinary submission.
    let mut raster = crate::output_scale::Raster::new((8, 8), 1.);
    raster.fill(255);
    let patch = Region::new((23, 37).into(), (8, 8).into());
    let page = crate::shell_ui::sprites::Page::indicator(&raster.into_buffer(), patch)
        .ok_or("invalid native indicator page")?;
    for (step, alpha) in [255u8, 160, 80, 40, 120, 200, 0, 0].into_iter().enumerate() {
        let index = step % 2;
        let sprites = alpha != 0;
        if sprites {
            if !output.stage_sprites(std::iter::once(&page), alpha)? {
                return Err("native foreground unavailable".into());
            }
            let batch = &output.pair.foreground.as_ref().unwrap().batch;
            if batch.uploaded != if step == 0 { 256 } else { 0 } {
                return Err("unexpected native foreground upload".into());
            }
        }
        {
            let mut fb = output.bind(renderer)?;
            if step == 0 {
                let mut pass = renderer.render(&mut fb, size, Transform::Flipped180)?;
                pass.clear([0., 0., 0., 1.].into(), &[whole])?;
                drop(pass.finish()?);
            }
        }
        let repair = if step < 2 { whole } else { patch };
        let release = output.submit(
            renderer,
            index,
            true,
            &[repair],
            step % 2 == 0,
            sprites,
            Some(OutputColor::new(80, None)),
        )?;
        super::dmabuf::wait_release(release)?;
        let value = (u16::from(alpha) * 4 / 5) as u8;
        let matches = output.slots[index].map(0, 0, size.w as u32, size.h as u32, |map| {
            (0..size.h).all(|y| {
                (0..size.w).all(|x| {
                    let pos = y as usize * map.stride() as usize + x as usize * 4;
                    let expected = if patch.contains((x, y)) { value } else { 0 };
                    map.buffer()[pos..pos + 3] == [expected; 3]
                })
            })
        })?;
        if !matches || (!sprites && output.pair.foreground.is_some()) {
            return Err(format!("native foreground mismatch at step {step}").into());
        }
    }
    println!(
        "  verified native foreground fade, one upload, six partial repairs and removal from both slots"
    );
    println!(
        "  verified native Vulkan selection and 12 shared output handoffs on {} without modesetting",
        output.name()
    );
    Ok(())
}

/// Exercise the external output route without opening a primary node. GBM maps
/// are a pixel oracle only; this test is not evidence of an atomic page flip.
pub(super) fn verify(gpu: &PhysicalDevice, device: &Device, family: u32) -> Result<(), Error> {
    const W: u32 = 197;
    const H: u32 = 113;
    let node = gpu
        .render_node()?
        .and_then(|node| node.dev_path())
        .ok_or("no render node")?;
    let open = || -> Result<_, Error> {
        Ok(GbmDevice::new(
            File::options().read(true).write(true).open(&node)?,
        )?)
    };
    let gbm = open()?;
    let display = unsafe { EGLDisplay::new(open()?)? };
    let mut renderer = crate::presentation::renderer(EGLContext::new(&display)?)?;
    let extent = vk::Extent2D {
        width: W,
        height: H,
    };
    let mut checked = 0;
    let size = (W as i32, H as i32).into();
    let whole = Region::from_size(size);
    for modifier in super::modifiers::sampled(gpu, &renderer)? {
        let mut stage =
            match super::modifiers::allocate_stage(&gbm, &mut renderer, extent, modifier) {
                Ok(stage) => stage,
                Err(error) => {
                    eprintln!(
                        "  skipped unavailable output stage {:#018x}: {error}",
                        u64::from(modifier)
                    );
                    continue;
                }
            };
        let slots = allocate_outputs(&gbm, extent)?;
        let mut targets = OutputPair::new(
            gpu,
            device,
            family,
            stage.clone(),
            [slots[0].export()?, slots[1].export()?],
        )?;
        let mut history = DamageHistory::default();
        let mut expected = vec![[0; 3]; (W * H) as usize];
        let mut partial = 0;
        for step in 0..24 {
            let index = step as usize % 2;
            let rect = if step == 0 {
                whole
            } else {
                Region::new(
                    ((step * 29) % 180, (step * 13) % 100).into(),
                    (15, 11).into(),
                )
            };
            let rgba = if step % 3 == 0 {
                [0u8, 32, 255, 255]
            } else {
                [128, step as u8, 2, 128]
            };
            let sync = {
                let mut fb = renderer.bind(&mut stage)?;
                let mut frame = renderer.render(&mut fb, size, Transform::Flipped180)?;
                frame.clear(rgba.map(|v| f32::from(v) / 255.).into(), &[rect])?;
                frame.finish()?
            };
            let acquire = sync.export();
            if acquire.is_none() {
                sync.wait()?;
            }
            // Simulate a loss of both buffer ages halfway through.
            let preserved = step % 12 >= 2;
            let damage = rect.into();
            let repair = history.repair(&damage, preserved.then_some(2), whole);
            if repair.pixels() < i64::from(W * H) {
                partial += 1;
            }
            // After both ages reset, the stage is still unadjusted. A
            // brightness pass must touch only repaired pixels in each slot.
            let color = (step >= 12).then(|| OutputColor::new(80, None));
            let release = targets.submit(
                gpu,
                device,
                index,
                preserved,
                repair.as_slice(),
                acquire,
                false,
                color,
            )?;
            super::dmabuf::wait_release(release)?;
            history.presented(damage);
            for y in rect.loc.y..rect.loc.y + rect.size.h {
                for x in rect.loc.x..rect.loc.x + rect.size.w {
                    expected[(y * size.w + x) as usize] = [rgba[2], rgba[1], rgba[0]];
                }
            }
            let mismatch = slots[index].map(0, 0, W, H, |map| {
                expected.iter().enumerate().find_map(|(i, rgb)| {
                    let offset = (i / W as usize) * map.stride() as usize + (i % W as usize) * 4;
                    let actual = &map.buffer()[offset..offset + 3];
                    let want = if color.is_some() {
                        rgb.map(|v| ((u16::from(v) * 4 + 2) / 5) as u8)
                    } else {
                        *rgb
                    };
                    (actual != want).then(|| (i, want, actual.to_vec()))
                })
            })?;
            if let Some((pixel, want, got)) = mismatch {
                return Err(format!(
                    "shared slot {index}, frame {step}, pixel {pixel}: wanted {want:?}, got {got:?}"
                )
                .into());
            }
        }
        if partial != 20 {
            return Err("expected 20 partial shared-output repairs".into());
        }
        println!(
            "  verified 24 alternating XRGB DMA-BUF output frames ({partial} partial repairs), stage {:#018x}",
            u64::from(modifier)
        );
        checked += 1;
    }
    if checked == 0 {
        return Err("no usable shared DMA-BUF output stage".into());
    }
    verify_native(gpu, &mut renderer)
}
