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

pub(super) struct Surface {
    api: khr::surface::Instance,
    handle: vk::SurfaceKHR,
    host: WinitHost,
    _events: WinitEventLoop,
    _entry: Entry,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // The host and instance outlive the surface, and all swapchains are scoped to present().
        unsafe { self.api.destroy_surface(self.handle, None) };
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
            _events: events,
            _entry: entry,
        })
    }

    pub fn supports(&self, physical: vk::PhysicalDevice, family: u32) -> Result<bool, vk::Result> {
        unsafe {
            self.api
                .get_physical_device_surface_support(physical, family, self.handle)
        }
    }

    pub fn present(&self, gpu: &PhysicalDevice, device: &Device, family: u32) -> Result<(), Error> {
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
        let (width, height): (u32, u32) = self.host.window().surface_size().into();
        let extent = if caps.current_extent.width == u32::MAX {
            vk::Extent2D {
                width: width.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                height: height.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
            }
        } else {
            caps.current_extent
        };
        if extent.width < 70 || extent.height < 40 {
            return Err("surface too small for verification scene".into());
        }
        let alpha = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
        ]
        .into_iter()
        .find(|flag| caps.supported_composite_alpha.contains(*flag))
        .ok_or("unsupported surface alpha mode")?;
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(self.handle)
            .min_image_count(caps.min_image_count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        let api = khr::swapchain::Device::new(gpu.instance().handle(), device);
        // The graphics family also owns presentation. All frame resources are destroyed
        // before the swapchain, and the final drain runs even after a presentation error.
        unsafe {
            let chain = guard(api.create_swapchain(&info, None)?, |chain| {
                api.destroy_swapchain(chain, None)
            });
            let images = api.get_swapchain_images(*chain)?;
            let queue = device.get_device_queue(family, 0);
            let pool = guard(
                device.create_command_pool(
                    &vk::CommandPoolCreateInfo::default().queue_family_index(family),
                    None,
                )?,
                |pool| device.destroy_command_pool(pool, None),
            );
            let cmd = device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(*pool)
                    .command_buffer_count(1),
            )?[0];
            let semaphore = || {
                device
                    .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
                    .map(|sem| guard(sem, |sem| device.destroy_semaphore(sem, None)))
            };
            let acquired = semaphore()?;
            let fence = guard(
                device.create_fence(&vk::FenceCreateInfo::default(), None)?,
                |fence| device.destroy_fence(fence, None),
            );
            let mut targets = Vec::new();
            for &image in &images {
                let view_info = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .format(format.format)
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
            let drain = guard((), |_| {
                let _ = device.device_wait_idle();
            });
            for _ in 0..images.len() + 1 {
                let (index, _) =
                    api.acquire_next_image(*chain, 3_000_000_000, *acquired, vk::Fence::null())?;
                let (view, done) = &targets[index as usize];
                device.reset_command_pool(*pool, vk::CommandPoolResetFlags::empty())?;
                device.begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )?;
                let present =
                    offscreen::render(device, cmd, images[index as usize], **view, extent, false)
                        .new_layout(vk::ImageLayout::PRESENT_SRC_KHR);
                device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&[present]),
                );
                device.end_command_buffer(cmd)?;
                let wait = [vk::SemaphoreSubmitInfo::default()
                    .semaphore(*acquired)
                    .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)];
                let signal = [vk::SemaphoreSubmitInfo::default()
                    .semaphore(**done)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
                let commands = [vk::CommandBufferSubmitInfo::default().command_buffer(cmd)];
                let submit = vk::SubmitInfo2::default()
                    .wait_semaphore_infos(&wait)
                    .command_buffer_infos(&commands)
                    .signal_semaphore_infos(&signal);
                device.queue_submit2(queue, &[submit], *fence)?;
                self.host.window().pre_present_notify();
                api.queue_present(
                    queue,
                    &vk::PresentInfoKHR::default()
                        .wait_semaphores(&[**done])
                        .swapchains(&[*chain])
                        .image_indices(&[index]),
                )?;
                device.wait_for_fences(&[*fence], true, 3_000_000_000)?;
                device.reset_fences(&[*fence])?;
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
