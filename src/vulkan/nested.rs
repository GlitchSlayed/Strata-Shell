//! Wayland WSI for the nested Vulkan bring-up path.
use super::{Error, Instance, PhysicalDevice, khr, offscreen, vk};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use scopeguard::guard;
use smithay::{
    backend::winit::{self, WinitEventLoop, WinitHost},
    reexports::{
        ash::{Device, Entry},
        winit::{dpi::PhysicalSize, window::WindowAttributes},
    },
};

pub(super) fn instance() -> Result<Instance, Error> {
    // VK_KHR_wayland_surface depends on VK_KHR_surface.
    Ok(unsafe {
        Instance::with_extensions(
            super::Version::VERSION_1_3,
            None,
            &[khr::surface::NAME, khr::wayland_surface::NAME],
        )?
    })
}

pub(super) struct Surface {
    api: khr::surface::Instance,
    handle: vk::SurfaceKHR,
    pub(super) host: WinitHost,
    verification_events: Option<WinitEventLoop>,
    _entry: Entry,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // The host and instance outlive the surface, and all swapchains are scoped to present().
        unsafe { self.api.destroy_surface(self.handle, None) };
    }
}

fn live_mode(modes: &[vk::PresentModeKHR]) -> vk::PresentModeKHR {
    if modes.contains(&vk::PresentModeKHR::MAILBOX) {
        vk::PresentModeKHR::MAILBOX
    } else {
        vk::PresentModeKHR::FIFO
    }
}

impl Surface {
    pub fn new(instance: &Instance) -> Result<Self, Error> {
        let (host, events) = winit::init_host(
            WindowAttributes::default()
                .with_surface_size(PhysicalSize::new(480, 320))
                .with_title("Strata Vulkan presentation check")
                .with_visible(true),
        )?;
        let mut surface = Self::from_host(instance, host)?;
        surface.verification_events = Some(events);
        Ok(surface)
    }

    pub fn from_host(instance: &Instance, host: WinitHost) -> Result<Self, Error> {
        let window = host.window();
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (
            window.display_handle()?.as_raw(),
            window.window_handle()?.as_raw(),
        ) else {
            return Err("nested Vulkan requires a Wayland host".into());
        };
        let info = vk::WaylandSurfaceCreateInfoKHR::default()
            .display(display.display.as_ptr().cast())
            .surface(surface.surface.as_ptr().cast());
        // The raw Wayland pointers stay valid while host and events are retained.
        let entry = unsafe { Entry::load()? };
        let wayland = khr::wayland_surface::Instance::new(&entry, instance.handle());
        let api = khr::surface::Instance::new(&entry, instance.handle());
        let handle = unsafe { wayland.create_wayland_surface(&info, None)? };
        Ok(Self {
            api,
            handle,
            host,
            verification_events: None,
            _entry: entry,
        })
    }

    /// Only a verification window owns its event loop here. The normal
    /// compositor controls its window on the main thread instead.
    pub(super) fn request_test_size(&mut self, width: u32, height: u32) -> Result<(), Error> {
        use smithay::reexports::winit::event_loop::pump_events::PumpStatus;
        let events = self
            .verification_events
            .as_mut()
            .ok_or("not a test window")?;
        let mut pump = || {
            let mut closed = false;
            let status = events.dispatch_new_events(|event| {
                closed |= matches!(event, winit::WinitEvent::CloseRequested);
            });
            if closed || matches!(status, PumpStatus::Exit(_)) {
                return Err("bridge verification window closed");
            }
            Ok(())
        };
        pump()?;
        let window = self.host.window();
        let requested = PhysicalSize::new(width, height);
        let _ = window.request_surface_size(requested.into());
        pump()?;
        let actual = window.surface_size();
        if actual != requested {
            return Err(format!("bridge resize requested {requested:?}, got {actual:?}").into());
        }
        Ok(())
    }

    pub fn supports(&self, physical: vk::PhysicalDevice, family: u32) -> Result<bool, vk::Result> {
        unsafe {
            self.api
                .get_physical_device_surface_support(physical, family, self.handle)
        }
    }

    /// FIFO on some nested hosts can leave a lone update queued across an
    /// idle interval. Prefer a replaceable, still vsynced image for the live
    /// shell. The standalone FIFO diagnostic keeps testing the mandatory mode.
    pub(super) fn live_mode(&self, gpu: &PhysicalDevice) -> Result<vk::PresentModeKHR, Error> {
        let modes = unsafe {
            self.api
                .get_physical_device_surface_present_modes(gpu.handle(), self.handle)?
        };
        Ok(live_mode(&modes))
    }

    pub fn swapchain_info(
        &self,
        gpu: &PhysicalDevice,
        width: u32,
        height: u32,
        usage: vk::ImageUsageFlags,
    ) -> Result<vk::SwapchainCreateInfoKHR<'static>, Error> {
        let physical = gpu.handle();
        let caps = unsafe {
            self.api
                .get_physical_device_surface_capabilities(physical, self.handle)?
        };
        let formats = unsafe {
            self.api
                .get_physical_device_surface_formats(physical, self.handle)?
        };
        let format = formats
            .into_iter()
            .find(|f| {
                f.format == vk::Format::B8G8R8A8_UNORM
                    && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
            })
            .ok_or("Wayland surface lacks BGRA8 UNORM/sRGB")?;
        let extent = if caps.current_extent.width == u32::MAX {
            vk::Extent2D {
                width: width.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                height: height.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
            }
        } else {
            caps.current_extent
        };
        if extent.width == 0 || extent.height == 0 {
            return Err("empty Wayland extent".into());
        }
        let alpha = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
        ]
        .into_iter()
        .find(|flag| caps.supported_composite_alpha.contains(*flag))
        .ok_or("unsupported surface alpha mode")?;
        if !caps.supported_usage_flags.contains(usage) {
            return Err(format!("Wayland swapchain lacks required image usage: {usage:?}").into());
        }
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(self.handle)
            .min_image_count(caps.min_image_count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        Ok(info)
    }

    pub fn present(&self, gpu: &PhysicalDevice, device: &Device, family: u32) -> Result<(), Error> {
        let (width, height) = self.host.window().surface_size().into();
        let info =
            self.swapchain_info(gpu, width, height, vk::ImageUsageFlags::COLOR_ATTACHMENT)?;
        let extent = info.image_extent;
        if extent.width < 70 || extent.height < 51 {
            return Err("surface too small for verification scene".into());
        }
        let bytes = u64::from(extent.width)
            .checked_mul(u64::from(extent.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or("swapchain extent overflow")?;
        let api = khr::swapchain::Device::new(gpu.instance().handle(), device);
        // The graphics family also owns presentation. All frame resources are destroyed
        // before the swapchain, and the final drain runs even after a presentation error.
        unsafe {
            let chain = guard(api.create_swapchain(&info, None)?, |chain| {
                api.destroy_swapchain(chain, None)
            });
            let images = api.get_swapchain_images(*chain)?;
            let queue = device.get_device_queue(family, 0);
            let semaphore = || {
                device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
                    .map(|sem| guard(sem, |sem| device.destroy_semaphore(sem, None)))
            };
            let mut targets = Vec::new();
            for &image in &images {
                let view_info = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .format(info.image_format)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .subresource_range(
                        vk::ImageSubresourceRange::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .level_count(1)
                            .layer_count(1),
                    );
                let view = guard(device.create_image_view(&view_info, None)?, |view| {
                    device.destroy_image_view(view, None)
                });
                // Reacquisition of this image protects reuse of its presentation semaphore.
                targets.push((view, semaphore()?));
            }
            let scene = offscreen::Scene::new(gpu, device, info.image_format, extent)?;
            let mut frames = super::frames::Frames::new(
                gpu,
                device,
                family,
                usize::try_from(bytes)?
                    .checked_add(offscreen::INSTANCE_BYTES)
                    .ok_or("staging overflow")?,
            )?;
            let drain = guard((), |_| {
                let _ = device.device_wait_idle();
            });
            for frame in 0..images.len() + 1 {
                let slot = frames.begin()?;
                let cmd = slot.cmd;
                let (index, _) = api.acquire_next_image(
                    *chain,
                    3_000_000_000,
                    slot.acquired,
                    vk::Fence::null(),
                )?;
                let (view, done) = &targets[index as usize];
                let pixels = offscreen::prepare(slot.mapped()?, extent);
                for (y, row) in pixels
                    .chunks_exact_mut(extent.width as usize * 4)
                    .enumerate()
                {
                    for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                        pixel.copy_from_slice(&offscreen::pattern(
                            x,
                            y,
                            (frame as u8).wrapping_mul(66),
                        ));
                    }
                }
                let present = offscreen::render(
                    device,
                    &scene,
                    slot.staging,
                    cmd,
                    images[index as usize],
                    **view,
                    extent,
                )
                .new_layout(vk::ImageLayout::PRESENT_SRC_KHR);
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&[present]),
                );
                let wait = [vk::SemaphoreSubmitInfo::default()
                    .semaphore(slot.acquired)
                    .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)];
                let signal = [vk::SemaphoreSubmitInfo::default()
                    .semaphore(**done)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
                slot.submit(device, queue, &wait, &signal)?;
                self.host.window().pre_present_notify();
                api.queue_present(
                    queue,
                    &vk::PresentInfoKHR::default()
                        .wait_semaphores(&[**done])
                        .swapchains(&[*chain])
                        .image_indices(&[index]),
                )?;
            }
            drop(drain);
            println!(
                "  submitted {} Wayland FIFO presents on {} swapchain images at {}x{}",
                images.len() + 1,
                images.len(),
                extent.width,
                extent.height
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{live_mode, vk::PresentModeKHR as Mode};

    #[test]
    fn prefer_mailbox_without_enabling_tearing() {
        assert_eq!(
            live_mode(&[Mode::FIFO, Mode::IMMEDIATE, Mode::MAILBOX]),
            Mode::MAILBOX
        );
        assert_eq!(
            live_mode(&[Mode::IMMEDIATE, Mode::FIFO_RELAXED, Mode::FIFO]),
            Mode::FIFO
        );
    }
}
