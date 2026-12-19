//! Vulkan startup checks. No Wayland globals are advertised by this probe.
use gpu_allocator::vulkan::{Allocator, AllocatorCreateDesc};
use smithay::{
    backend::{
        drm::DrmNode,
        vulkan::{Instance, PhysicalDevice, version::Version},
    },
    reexports::ash::{ext, khr, vk},
};
use std::{ffi::OsString, path::Path};

mod atlas;
mod client;
mod dmabuf;
#[cfg(test)]
pub(crate) use dmabuf::{verify_detached_clients, verify_timeline_client};
#[cfg(test)]
mod explicit;
mod frames;
mod foreground;
mod live;
pub(crate) use live::Presentation;
mod modifiers;
mod nested;
mod offscreen;
mod quad;
mod sampled_present;
mod scanout;
pub(crate) use scanout::NativeOutput;
mod texture;
mod upload;
mod wallpaper;

type Error = Box<dyn std::error::Error>;

struct LogicalDevice(smithay::reexports::ash::Device);
impl Drop for LogicalDevice {
    fn drop(&mut self) {
        unsafe { self.0.destroy_device(None) }
    }
}

fn allocator(
    gpu: &PhysicalDevice,
    device: &smithay::reexports::ash::Device,
) -> Result<Allocator, Error> {
    Ok(Allocator::new(&AllocatorCreateDesc {
        instance: gpu.instance().handle().clone(),
        device: device.clone(),
        physical_device: gpu.handle(),
        debug_settings: Default::default(),
        buffer_device_address: false,
        allocation_sizes: Default::default(),
    })?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Probe {
    Composition,
    LinuxInterop,
    LiveNested,
    DmaBuf,
}

pub fn check(mut args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let mut args = args.by_ref().peekable();
    if let Some(mode) = args.next_if(|arg| arg == "--bridge" || arg == "--sampled-bridge") {
        if args.next().is_some() {
            return Err("bridge checks take no additional arguments".into());
        }
        return live::verify(mode == "--sampled-bridge");
    }
    let nested = args.next_if(|arg| arg == "--nested").is_some();
    let probe = if args.next_if(|arg| arg == "--composition").is_some() {
        Probe::Composition
    } else if args.next_if(|arg| arg == "--dmabuf").is_some() {
        Probe::DmaBuf
    } else {
        Probe::LinuxInterop
    };
    let path = args.next();
    if args.next().is_some()
        || path
            .as_ref()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"--"))
    {
        return Err(
            "Usage: strata-shell --check-vulkan [--nested] [--composition | --dmabuf] [DRM_NODE]"
                .into(),
        );
    }
    let node = path
        .map(|path| DrmNode::from_path(Path::new(&path)))
        .transpose()?;
    let instance = if nested {
        nested::instance()?
    } else {
        Instance::new(Version::VERSION_1_3, None)?
    };
    let surface = nested
        .then(|| nested::Surface::new(&instance))
        .transpose()?;
    if instance.api_version() < Version::VERSION_1_3 {
        return Err(format!("Vulkan loader only supports {}", instance.api_version()).into());
    }
    let mut ready = false;
    for gpu in PhysicalDevice::enumerate(&instance)? {
        let primary = gpu.primary_node().ok().flatten();
        let render = gpu.render_node().ok().flatten();
        println!(
            "{} API {} primary={primary:?} render={render:?}",
            gpu.name(),
            gpu.api_version()
        );
        if node.is_some() && node != primary && node != render {
            println!("  rejected: DRM node mismatch");
            continue;
        }
        match run_probe(&gpu, surface.as_ref(), probe) {
            Ok(()) if nested => return Ok(()),
            Ok(()) => ready = true,
            Err(error) => println!("  rejected: {error}"),
        }
    }
    if !ready {
        return Err(match probe {
            Probe::Composition => "no matching Vulkan device passed the composition probe",
            _ => "no matching Vulkan device passed the Linux interop probe",
        }
        .into());
    }
    Ok(())
}

fn run_probe(
    gpu: &PhysicalDevice,
    surface: Option<&nested::Surface>,
    probe: Probe,
) -> Result<(), Error> {
    with_device(gpu, surface, probe, |device, family| {
        if probe == Probe::DmaBuf {
            dmabuf::verify(gpu, device, family)?;
            scanout::verify(gpu, device, family)?;
        }
        offscreen::verify(gpu, device, family, &[None; 4])?;
        offscreen::verify_controls(gpu, device, family)?;
        offscreen::verify_atlas(gpu, device, family,false)?;
        println!("  verified 15 × 96x64 icon atlas frames, including 5 moves without image uploads");
        println!("  verified 5 × 96x64 BGRA8 rounded control batches at 100%, 125%, 150%, 175% and 200%");
        println!(
            "  verified 4 × 96x64 BGRA8 frames: sampled crop, clipping, opacity and synchronized readback"
        );
        if let Some(surface) = surface {
            surface.present(gpu, device, family)?;
        }
        Ok(())
    })
}

fn with_device(
    gpu: &PhysicalDevice,
    surface: Option<&nested::Surface>,
    probe: Probe,
    run: impl FnOnce(&smithay::reexports::ash::Device, u32) -> Result<(), Error>,
) -> Result<(), Error> {
    let (device, family) = open_device(gpu, surface, probe)?;
    let device = scopeguard::guard(device, |device| unsafe { device.destroy_device(None) });
    run(&device, family)
}

fn open_device(
    gpu: &PhysicalDevice,
    surface: Option<&nested::Surface>,
    probe: Probe,
) -> Result<(smithay::reexports::ash::Device, u32), Error> {
    if gpu.api_version() < Version::VERSION_1_3 {
        return Err("Vulkan 1.3 required".into());
    }
    let instance = gpu.instance().handle();
    let physical = gpu.handle();
    let mut features = vk::PhysicalDeviceVulkan13Features::default();
    let mut present_id = vk::PhysicalDevicePresentIdFeaturesKHR::default();
    let mut present_wait = vk::PhysicalDevicePresentWaitFeaturesKHR::default();
    let mut available = vk::PhysicalDeviceFeatures2::default().push_next(&mut features);
    if probe == Probe::LiveNested {
        if !gpu.has_device_extension(khr::present_id::NAME)
            || !gpu.has_device_extension(khr::present_wait::NAME)
        {
            return Err("nested Vulkan lock confirmation needs VK_KHR_present_id and VK_KHR_present_wait; use the default GLES presenter".into());
        }
        available = available
            .push_next(&mut present_id)
            .push_next(&mut present_wait);
    }
    // The physical handle belongs to this instance, and the feature chain lives through the query.
    let queues = unsafe {
        instance.get_physical_device_features2(physical, &mut available);
        instance.get_physical_device_queue_family_properties(physical)
    };
    if features.dynamic_rendering == 0 || features.synchronization2 == 0 {
        return Err(format!(
            "dynamicRendering={} synchronization2={}",
            features.dynamic_rendering, features.synchronization2
        )
        .into());
    }
    let mut selected = None;
    for (index, queue) in queues.iter().enumerate() {
        if queue.queue_count > 0 && queue.queue_flags.contains(vk::QueueFlags::GRAPHICS) {
            let family = index as u32;
            if let Some(surface) = surface
                && !surface.supports(physical, family)?
            {
                continue;
            }
            selected = Some(family);
            break;
        }
    }
    let family = selected.ok_or("no compatible graphics queue")?;
    let mut extensions = if probe == Probe::Composition {
        Vec::new()
    } else {
        vec![
            khr::external_memory_fd::NAME,
            ext::external_memory_dma_buf::NAME,
            ext::image_drm_format_modifier::NAME,
            khr::external_semaphore_fd::NAME,
            ext::queue_family_foreign::NAME,
        ]
    };
    if surface.is_some() {
        extensions.push(khr::swapchain::NAME);
    }
    if probe == Probe::LiveNested {
        if present_id.present_id == 0 || present_wait.present_wait == 0 {
            return Err(
                "nested Vulkan lacks presentation confirmation; use the default GLES presenter"
                    .into(),
            );
        }
        extensions.extend([khr::present_id::NAME, khr::present_wait::NAME]);
    }
    for &name in &extensions {
        if !gpu.has_device_extension(name) {
            return Err(format!("missing {}", name.to_string_lossy()).into());
        }
    }
    if probe == Probe::Composition {
        println!("  composition only; DMA-BUF and SYNC_FD not probed");
    } else {
        check_interop(gpu, family)?;
    }
    let queue = [vk::DeviceQueueCreateInfo::default()
        .queue_family_index(family)
        .queue_priorities(&[1.0])];
    let names = extensions
        .iter()
        .map(|name| name.as_ptr())
        .collect::<Vec<_>>();
    let mut enabled = vk::PhysicalDeviceVulkan13Features::default()
        .dynamic_rendering(true)
        .synchronization2(true);
    let mut info = vk::DeviceCreateInfo::default()
        .queue_create_infos(&queue)
        .enabled_extension_names(&names)
        .push_next(&mut enabled);
    let mut id = vk::PhysicalDevicePresentIdFeaturesKHR::default().present_id(true);
    let mut wait = vk::PhysicalDevicePresentWaitFeaturesKHR::default().present_wait(true);
    if probe == Probe::LiveNested {
        info = info.push_next(&mut id).push_next(&mut wait);
    }
    let device = unsafe { instance.create_device(physical, &info, None)? };
    Ok((device, family))
}

fn check_interop(gpu: &PhysicalDevice, family: u32) -> Result<(), Error> {
    let instance = gpu.instance().handle();
    let physical = gpu.handle();
    let sync_fd = vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD;
    let mut semaphore = vk::ExternalSemaphoreProperties::default();
    // Query binary semaphore payloads for Linux sync_file exchange.
    unsafe {
        instance.get_physical_device_external_semaphore_properties(
            physical,
            &vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(sync_fd),
            &mut semaphore,
        );
    }
    let required = vk::ExternalSemaphoreFeatureFlags::IMPORTABLE
        | vk::ExternalSemaphoreFeatureFlags::EXPORTABLE;
    if !semaphore.external_semaphore_features.contains(required) {
        return Err("SYNC_FD semaphore import and export required".into());
    }
    let format = vk::Format::B8G8R8A8_UNORM;
    let mut imports = 0;
    let mut exports = 0;
    for modifier in gpu.get_format_modifier_properties(format)? {
        let id = modifier.drm_format_modifier;
        let sampled = external_image(gpu, format, id, vk::ImageUsageFlags::SAMPLED)?;
        let target = external_image(gpu, format, id, vk::ImageUsageFlags::COLOR_ATTACHMENT)?;
        imports += usize::from(sampled.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE));
        exports += usize::from(target.contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE));
    }
    println!(
        "  graphics family {family}, max 2D {}, BGRA8 modifiers: {imports} sampled imports, {exports} color exports",
        gpu.limits().max_image_dimension2_d
    );
    if imports == 0 || exports == 0 {
        return Err("insufficient BGRA8 DMA-BUF support".into());
    }
    Ok(())
}

fn external_image(
    gpu: &PhysicalDevice,
    format: vk::Format,
    modifier: u64,
    usage: vk::ImageUsageFlags,
) -> Result<vk::ExternalMemoryFeatureFlags, vk::Result> {
    let mut drm = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut handle = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let input = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(usage)
        .push_next(&mut drm)
        .push_next(&mut handle);
    let mut external = vk::ExternalImageFormatProperties::default();
    let mut output = vk::ImageFormatProperties2::default().push_next(&mut external);
    // Both extension chains remain valid until the synchronous query returns.
    match unsafe {
        gpu.instance()
            .handle()
            .get_physical_device_image_format_properties2(gpu.handle(), &input, &mut output)
    } {
        Ok(()) => Ok(external.external_memory_properties.external_memory_features),
        Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => Ok(vk::ExternalMemoryFeatureFlags::empty()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
pub(crate) fn verify_client_uploads(
    previous: &smithay::backend::renderer::element::surface::SurfaceTreeSnapshot,
    current: &smithay::backend::renderer::element::surface::SurfaceTreeSnapshot,
) -> Result<(), Error> {
    let instance = Instance::new(Version::VERSION_1_3, None)?;
    let gpu = PhysicalDevice::enumerate(&instance)?
        .next()
        .ok_or("missing Vulkan device")?;
    with_device(&gpu, None, Probe::Composition, |device, family| {
        let old = previous.buffers().next().ok_or("missing old attachment")?;
        let new = current.buffers().next().ok_or("missing new attachment")?;
        let first = Some((&**old, [20, 40, 80, 128]));
        let second = Some((&**new, [16, 32, 64, 255]));
        // Change the contents of both slots on the second trip around the ring.
        offscreen::verify(&gpu, device, family, &[first, second, second, first])
    })
}

#[test]
fn composition_cannot_mask_interop_checks() {
    for flags in [
        &["--composition", "--dmabuf"][..],
        &["--dmabuf", "--composition"],
        &["--nested", "--composition", "--dmabuf"],
        &["--composition", "--bridge"],
    ] {
        let error = check(flags.iter().map(OsString::from)).unwrap_err();
        assert!(
            error.to_string().starts_with("Usage:"),
            "{flags:?}: {error}"
        );
    }
}
