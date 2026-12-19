//! GLES composes into a persistent target. Scanout slots rotate only after a matching flip.
use super::flip::{FlipTiming, PageFlip, Submitted, Trace};
use super::{Candidate, Connector, Direct, Error, Scanout, Slot};
use crate::output_damage::{DamageHistory, DamageSet, Region};
use drm::buffer::Buffer;
use drm::control::Device;
use smithay::{
    backend::{
        allocator::{Fourcc, dmabuf::Dmabuf, gbm::GbmDevice},
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            Bind, ExportMem, Frame, Renderer,
            gles::{GlesRenderer, GlesTarget, GlesTexture},
        },
    },
    reexports::drm,
    utils::{Rectangle, Transform},
};
use std::{fs::File, path::Path, sync::Arc, time::{Duration, Instant}};

// The native desktop has already been composited. Its RGB must overwrite
// recycled scanout pixels regardless of any alpha bits left in the stage.
const OUTPUT_FORMAT: Fourcc = Fourcc::Xbgr8888;

mod transfer;
mod composition;
use composition::Composition;
use transfer::{Transfer, TransferPolicy};

pub(crate) struct Graphics {
    submitted: Option<Submitted>,
    pub(crate) renderer: GlesRenderer,
    pub(crate) software_renderer: bool,
    // Restore the original CRTCs before dropping any imported target.
    scanout: Scanout,
    composition: Composition,
    transfer_policy: TransferPolicy,
    history: DamageHistory,
    populated: [bool; 2],
    trace: Trace,
}
fn same_device(primary: &Path, device: &EGLDevice) -> bool {
    if device
        .drm_device_path()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .as_deref()
        == Some(primary)
    {
        return true;
    }
    let sysfs = |p: &Path| {
        Some(
            Path::new("/sys/class/drm")
                .join(p.file_name()?)
                .join("device")
                .canonicalize()
                .ok()?,
        )
    };
    let target = sysfs(primary);
    target.is_some() && device.render_device_path().ok().and_then(|p| sysfs(&p)) == target
}
fn renderer(
    device: impl smithay::backend::egl::native::EGLNativeDisplay + 'static,
) -> Result<GlesRenderer, Error> {
    let display = unsafe { EGLDisplay::new(device) }?;
    let context = EGLContext::new(&display)?;
    Ok(crate::presentation::renderer(context)?)
}

impl Graphics {
    pub(crate) fn new(output: Arc<Connector>) -> Result<Self, Error> {
        let allow_software = std::env::args_os().any(|arg| arg == "--allow-software-rendering");
        // GBM ties EGL imports and exports to this DRM device even on drivers
        // without an enumerated EGLDevice/render node (notably kms_swrast).
        // Use a separate file description: GBM owns its GEM handle namespace.
        let gbm = || -> Result<GlesRenderer, Error> {
            let fd = File::options().read(true).write(true).open(&output.path)?;
            renderer(GbmDevice::new(fd)?)
        };
        let mut renderer = gbm().or_else(|gbm_error| {
            let mut devices: Vec<_> = EGLDevice::enumerate()?.collect();
            let selected = devices
                .iter()
                .position(|d| !d.is_software() && same_device(&output.path, d))
                .or_else(|| {
                    devices
                        .iter()
                        .position(|d| allow_software && d.is_software())
                });
            let Some(index) = selected else {
                return Err(gbm_error);
            };
            renderer(devices.swap_remove(index))
        })?;
        let software = crate::presentation::check_renderer(&mut renderer)?;
        let force_gles = std::env::var_os("STRATA_PROFILE_KMS_GLES").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        let transfer_policy = TransferPolicy::new(software, force_gles);
        let (composition, slots) = Composition::prepare(
            &output, &mut renderer, transfer_policy, output.mode.size.into(), None,
        )?;
        let scanout = Scanout::with_slots(output, slots)?;
        composition.log(software);
        let trace = Trace::open(&scanout.output);
        let mut gpu=Self {
            submitted: None,
            software_renderer: software,
            trace,
            renderer,
            scanout,
            composition,
            transfer_policy,
            history: Default::default(),
            populated: [false; 2],
        };
        if gpu.scanout.output.adaptive_sync.attached()
            && let Ok(config) = strata_shell::config::Config::load()
            && let Some(&requested) = config.native_modes.get(&gpu.scanout.output.group_key)
            && let Err(error) = gpu.change_mode(requested, super::modes::ModeUse::Apply)
        {
            eprintln!("Cannot restore saved display mode: {error}");
        }
        Ok(gpu)
    }
    pub(crate) fn current_mode(&self) -> strata_shell::native_display::mode::Mode {
        super::modes::choice(self.scanout.output.current_mode())
    }
    pub(crate) fn output(&self) -> &Arc<Connector> {
        &self.scanout.output
    }
    pub(crate) fn change_mode(
        &mut self,
        mode: strata_shell::native_display::mode::Mode,
        usage: super::modes::ModeUse,
    ) -> Result<(), Error> {
        let output = &self.scanout.output;
        let unchanged = mode == self.current_mode();
        // Releasing a no-change preview has no controller state to restore.
        if !unchanged || usage == super::modes::ModeUse::Apply {
            output.validate_mode(mode, usage)?;
        }
        if unchanged {
            return Ok(());
        }
        let index = output.catalog.index(mode)?;
        if (mode.width, mode.height) == self.size().into() {
            let req = drm::control::atomic::AtomicModeReq::new();
            output.commit_mode(req, index)?;
            self.scanout.changed = true;
            return Ok(());
        }
        let size = (mode.width as u32, mode.height as u32);
        let (composition, slots) = Composition::prepare(
            output, &mut self.renderer, self.transfer_policy,
            (mode.width, mode.height), Some(index),
        )?;
        let mut req = output.request_size(slots[0].framebuffer, size)?;
        if let Some((index, _)) = self
            .scanout
            .active
            .as_ref()
            .and_then(|a| a.overlay.as_ref())
        {
            output.restore_overlay(&mut req, *index)?;
        }
        output.commit_mode(req, index)?;
        self.scanout.changed = true;
        self.scanout.next = 1;
        self.scanout.active = None;
        self.scanout.imports = Default::default();
        self.scanout.rejected_overlay = None;
        self.history = Default::default();
        self.populated = [false; 2];
        composition.log(self.software_renderer);
        self.composition = composition;
        self.scanout.slots = slots;
        Ok(())
    }
    pub(crate) fn size(&self) -> smithay::utils::Size<i32, smithay::utils::Physical> {
        self.scanout.output.current_mode().size
    }
    pub(crate) fn bind(&mut self) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Error> {
        let fb = self.composition.bind(&mut self.renderer)?;
        Ok((&mut self.renderer, fb))
    }
    pub(crate) fn refresh_policy_changed(&self, requested: Option<bool>) -> bool {
        self.scanout.refresh_policy.changed(requested)
    }

    pub(crate) fn set_adaptive_sync(&mut self, value: Option<bool>) {
        let output = &self.scanout.output;
        self.scanout.refresh_policy.apply(&output.adaptive_sync, value, &output.card);
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn preferred_imports(
        &mut self,
        device: libc::dev_t,
    ) -> smithay::backend::allocator::format::FormatSet {
        if let Composition::Vulkan(output) = &self.composition
            && std::env::var_os("STRATA_PROFILE_KMS_COMPOSE_ONLY").as_deref()
                != Some(std::ffi::OsStr::new("1"))
        {
            return output.preferred_imports(&mut self.renderer, device);
        }
        Default::default()
    }

    pub(crate) fn client_active(&self) -> bool {
        #[cfg(feature = "vulkan")]
        if let Composition::Vulkan(output) = &self.composition
            && output.client_active()
        {
            return true;
        }
        self.scanout.active.is_some()
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn vulkan_stage(&self) -> bool {
        matches!(self.composition, Composition::Vulkan(_))
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn holds_stack(
        &self,
        scene: &crate::client_scene::SampledScene,
        bounds: Option<Region>,
        color: crate::output_color::OutputColor,
    ) -> bool {
        self.submitted.is_none() && self.scanout.active.is_none()
            && matches!(&self.composition, Composition::Vulkan(output)
                if output.holds_stack(scene, bounds, color.active().then_some(color)))
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn present_client(
        &mut self,
        scene: &crate::client_scene::SampledScene,
        indicator: Option<Region>,
        color: Option<crate::output_color::OutputColor>,
    ) -> Result<Option<crate::presentation::PresentedClient>, Error> {
        // Direct scanout owns its client until a replacing flip. Use the
        // established composition handoff to exit it before sampling again.
        if self.scanout.active.is_some() || self.submitted.is_some() {
            return Ok(None);
        }
        let Composition::Vulkan(output) = &mut self.composition else {
            return Ok(None);
        };
        let start = self.trace.enabled().then(Instant::now);
        let slot = self.scanout.next;
        let Some(frame) = output.render_client(scene, indicator, color, slot, self.populated[slot], &self.history)? else {
            return Ok(None);
        };
        let transferred = start.map(|_| Instant::now());
        let hint = self.scanout.submit_composited(None, &frame.damage)?;
        self.submitted = Some(Submitted {
            damage: frame.damage.clone(),
            repair_pixels: frame.repair_pixels,
            fenced: false,
            hint,
            timing: start.zip(transferred).map(|(start, end)| (end - start, end)),
        });
        // Do not publish layer stamps or advance the slot until every
        // mirrored connector has confirmed the shared image.
        let mut flip = self.take_flip().expect("submitted native client");
        flip.route = "vulkan-client";
        let flip_wait = flip.wait(None)?;
        self.retire(flip);
        let result = crate::presentation::PresentedClient {
            pixels: [frame.damage.pixels(), frame.repair_pixels],
            upload: frame.upload,
            flip_wait,
        };
        let Composition::Vulkan(output) = &mut self.composition else {
            unreachable!("native presentation cannot change during a flip")
        };
        output.client_presented(scene, frame);
        Ok(Some(result))
    }

    pub(crate) fn direct(&mut self, client: &Candidate) -> Result<Direct, Error> {
        let result = self.scanout.direct(client)?;
        if let Direct::Flipped(start, wait) = result {
            #[cfg(feature = "vulkan")]
            if let Composition::Vulkan(output) = &mut self.composition {
                output.leave_client();
            }
            let tests = self.scanout.take_plane_counts();
            self.trace.record(
                &self.scanout.events,
                tests,
                FlipTiming {
                    commit: start.elapsed(),
                    wait,
                    ..Default::default()
                },
                [0, 0],
                if client.has_overlay() {
                    "overlay"
                } else {
                    "direct"
                },
                false,
                Default::default(),
            );
        }
        Ok(result)
    }
    #[cfg(feature = "vulkan")]
    pub(crate) fn stage_sprites<'a>(
        &mut self,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
        pages: impl Iterator<Item = &'a crate::shell_ui::sprites::Page> + Clone,
        alpha: u8,
    ) -> Result<bool, Error> {
        if self.size() == size && let Composition::Vulkan(output) = &mut self.composition {
            return output.stage_sprites(pages, alpha);
        }
        Ok(false)
    }

    pub(crate) fn submit(
        &mut self,
        dirty: &[Region],
        defer: bool,
        color: Option<crate::output_color::OutputColor>,
    ) -> Result<Duration, Error> {
        self.submit_stage(dirty, defer, color, false)
    }

    pub(crate) fn submit_stage(
        &mut self,
        dirty: &[Region],
        defer: bool,
        color: Option<crate::output_color::OutputColor>,
        sprites: bool,
    ) -> Result<Duration, Error> {
        debug_assert!(self.submitted.is_none());
        let slot = self.scanout.next;
        let whole = Region::from_size(self.size());
        // A sampled image did not update the retained GLES desktop.
        // Restore the entire slot, including when a lock or blank replaces it.
        let mut damage = if self.client_active() { whole.into() } else { DamageSet::default() };
        #[cfg(feature = "vulkan")]
        if let Composition::Vulkan(output) = &mut self.composition {
            output.leave_client();
        }
        for r in dirty {
            if let Some(clipped) = r.intersection(whole) {
                damage.add(clipped);
            }
        }
        let repair = self
            .history
            .repair(&damage, self.populated[slot].then_some(2), whole);
        let start = self.trace.enabled().then(Instant::now);
        let acquire = self.transfer_frame(slot, whole, repair.as_slice(), color, sprites)?;
        let transferred = start.map(|_| Instant::now());
        let hint = self.scanout.submit_composited(acquire.as_ref(), &damage)?;
        self.submitted = Some(Submitted {
            damage,
            repair_pixels: repair.pixels(),
            fenced: acquire.is_some(),
            hint,
            timing: start
                .zip(transferred)
                .map(|(start, end)| (end - start, end)),
        });
        if defer { Ok(Duration::ZERO) } else { self.finish_flip() }
    }

    fn transfer_frame(
        &mut self,
        slot: usize,
        whole: Region,
        repair: &[Region],
        _color: Option<crate::output_color::OutputColor>,
        _sprites: bool,
    ) -> Result<Option<std::os::fd::OwnedFd>, Error> {
        let pass_fence = self.scanout.output.heads.iter()
            .all(|head| head.props.contains_key("IN_FENCE_FD"));
        let (stage, transfer) = match &mut self.composition {
            #[cfg(feature = "vulkan")]
            Composition::Vulkan(output) => return output.submit(
                &mut self.renderer, slot, self.populated[slot], repair, pass_fence, _sprites, _color,
            ),
            Composition::Gles { stage, transfer } => (stage, transfer),
        };
        let buffers = match transfer {
            Transfer::Gpu(buffers) => buffers,
            Transfer::Readback(shared) => {
                read_slot(
                    &mut self.renderer,
                    stage,
                    &mut self.scanout.slots[slot],
                    shared.as_ref().map(|buffers| &buffers[slot]),
                    whole.size.h,
                    repair,
                )?;
                return Ok(None);
            }
        };
        let error: Error = match self.renderer.bind(&mut buffers[slot]) {
            Ok(mut target) => {
                let sync =
                    copy_to_scanout(&mut self.renderer, &mut target, stage, whole, repair)?;
                let fence = pass_fence.then(|| sync.export()).flatten();
                if fence.is_none() {
                    sync.wait()?;
                }
                return Ok(fence);
            }
            Err(error) => error.into(),
        };
        if !self.transfer_policy.can_recover(&error) {
            return Err(error);
        }

        // Binding failed before any draw to this slot. Its previous flip has
        // retired. The original repair therefore still describes the work due.
        read_slot(
            &mut self.renderer,
            stage,
            &mut self.scanout.slots[slot],
            Some(&buffers[slot]),
            whole.size.h,
            repair,
        )
        .map_err(|read| {
            format!("Scanout DMA-BUF bind failed ({error}). Readback failed ({read})")
        })?;
        *transfer = Transfer::Readback(Some(buffers.clone()));
        eprintln!("Scanout DMA-BUF bind failed ({error}). Using GLES readback for these slots");
        Ok(None)
    }

    pub(crate) fn pending_flip(&self) -> bool {
        self.submitted.is_some()
    }

    pub(crate) fn can_look_ahead(&mut self) -> std::io::Result<bool> {
        if self.submitted.is_none() || self.scanout.active.is_some() {
            return Ok(false);
        }
        let output = &self.scanout.output;
        Ok(!output.probe_flip(&mut self.scanout.events)?)
    }

    pub(crate) fn trace_preparation(&self) -> bool {
        self.trace.monotonic
    }

    pub(crate) fn take_flip(&mut self) -> Option<PageFlip> {
        Some(PageFlip {
            frame: self.submitted.take()?,
            output: self.scanout.output.clone(),
            events: std::mem::take(&mut self.scanout.events),
            trace: std::mem::take(&mut self.trace),
            tests: self.scanout.take_plane_counts(),
            route: self.composition.route(),
        })
    }

    pub(crate) fn retire(&mut self, flip: PageFlip) {
        self.trace = flip.trace;
        self.scanout.events = flip.events;
        self.populated[self.scanout.next] = true;
        self.history.presented(flip.frame.damage);
        self.scanout.retire_composited();
    }

    pub(crate) fn finish_flip(&mut self) -> Result<Duration, Error> {
        let Some(mut flip) = self.take_flip() else { return Ok(Duration::ZERO) };
        let wait = flip.wait(None)?;
        self.retire(flip);
        Ok(wait)
    }
}
impl Drop for Graphics {
    fn drop(&mut self) {
        // A failed lookahead draw can unwind with the previous commit still in flight.
        if let Err(error) = self.finish_flip() {
            eprintln!("Could not drain KMS page flip before restoration: {error}");
        }
    }
}
// GLES shell textures and KMS scanout use opposite row origins.
fn copy_to_scanout(
    gpu: &mut GlesRenderer,
    target: &mut GlesTarget<'_>,
    stage: &GlesTexture,
    whole: Region,
    repair: &[Region],
) -> Result<smithay::backend::renderer::sync::SyncPoint, smithay::backend::renderer::gles::GlesError>
{
    let mut frame = gpu.render(target, whole.size, Transform::Normal)?;
    frame.render_texture_from_to(
        stage,
        Rectangle::from_size((whole.size.w as f64, whole.size.h as f64).into()),
        whole,
        repair,
        &[],
        Transform::Flipped180,
        1.,
        None,
        &[],
    )?;
    frame.finish()
}
fn read_slot(
    renderer: &mut GlesRenderer,
    stage: &mut GlesTexture,
    slot: &mut Slot,
    shared: Option<&Dmabuf>,
    height: i32,
    repair: &[Region],
) -> Result<(), Error> {
    if repair.is_empty() {
        return Ok(());
    }
    let storage = slot.storage.as_mut().ok_or("cannot map a PRIME slot as dumb storage")?;
    let pitch = storage.pitch() as usize;
    let mut dst = slot.card.map_dumb_buffer(storage)?;
    transfer::write_slot(shared, || {
        Ok(read_pixels(renderer, stage, height, pitch, &mut dst, repair)?)
    })
}

fn read_pixels(
    gpu: &mut GlesRenderer,
    stage: &mut GlesTexture,
    height: i32,
    pitch: usize,
    dst: &mut [u8],
    regions: &[Region],
) -> Result<(), smithay::backend::renderer::gles::GlesError> {
    let framebuffer = gpu.bind(stage)?;
    for r in regions {
        let area = Rectangle::new(
            (r.loc.x, height - r.loc.y - r.size.h).into(),
            (r.size.w, r.size.h).into(),
        );
        let map = gpu.copy_framebuffer(&framebuffer, area, Fourcc::Abgr8888)?;
        let pixels = gpu.map_texture(&map)?;
        let row = r.size.w as usize * 4;
        for (y, src) in pixels.chunks_exact(row).rev().enumerate() {
            let start = (r.loc.y as usize + y) * pitch + r.loc.x as usize * 4;
            let (destination, _) = dst[start..start + row].as_chunks_mut::<4>();
            let (source, _) = src.as_chunks::<4>();
            for (to, from) in destination.iter_mut().zip(source) {
                // RGBA bytes form the integer 0xRRGGBBAA. Store opaque
                // 0xFFRRGGBB in DRM's little-endian XRGB8888 memory layout.
                let rgb = u32::from_be_bytes(*from) >> 8;
                *to = (0xff00_0000 | rgb).to_le_bytes();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
