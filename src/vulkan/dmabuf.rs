//! Import explicit DRM modifier layouts into dedicated Vulkan image allocations.
use super::{Error, PhysicalDevice, external_image, frames::Frames, khr, vk};
use scopeguard::{ScopeGuard, guard};
use smithay::{
    backend::allocator::{
        Buffer, Fourcc, Modifier,
        dmabuf::{AsDmabuf, Dmabuf},
        gbm::{GbmBuffer, GbmDevice},
    },
    reexports::ash::Device,
};
use std::{
    fs::File,
    os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
};

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
const HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

pub(super) struct Imported {
    device: Device,
    pub(super) image: vk::Image,
    memory: vk::DeviceMemory,
    _attachment: Dmabuf,
}

impl Drop for Imported {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Imported {
    pub(super) fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        buffer: Dmabuf,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, Error> {
        let format = buffer.format();
        if !matches!(format.code, Fourcc::Argb8888 | Fourcc::Xrgb8888)
            || format.modifier == Modifier::Invalid
        {
            return Err("expected an explicit ARGB8888 or XRGB8888 layout".into());
        }
        let modifier = u64::from(format.modifier);
        let caps = gpu
            .get_format_modifier_properties(FORMAT)?
            .into_iter()
            .find(|p| p.drm_format_modifier == modifier)
            .ok_or("unknown BGRA8 modifier")?;
        if buffer.num_planes() != caps.drm_format_modifier_plane_count as usize {
            return Err("DMA-BUF plane count disagrees with modifier".into());
        }
        if !external_image(gpu, FORMAT, modifier, usage)?
            .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        {
            return Err("modifier cannot be imported for requested usage".into());
        }
        let mut handles = buffer.handles();
        let fd = handles
            .next()
            .ok_or("DMA-BUF missing plane 0")?
            .try_clone_to_owned()?;
        let file = File::from(fd);
        let metadata = file.metadata()?;
        use std::os::unix::fs::MetadataExt;
        for plane in handles {
            let other = File::from(plane.try_clone_to_owned()?).metadata()?;
            if (metadata.dev(), metadata.ino()) != (other.dev(), other.ino()) {
                return Err("disjoint DMA-BUF allocations require separate plane bindings".into());
            }
        }
        let layouts: Vec<_> = buffer
            .offsets()
            .zip(buffer.strides())
            .map(|(offset, stride)| {
                vk::SubresourceLayout::default()
                    .offset(offset.into())
                    .row_pitch(stride.into())
            })
            .collect();
        let mut layout = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(modifier)
            .plane_layouts(&layouts);
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(HANDLE);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(FORMAT)
            .extent(vk::Extent3D {
                width: buffer.width(),
                height: buffer.height(),
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(usage)
            .push_next(&mut external)
            .push_next(&mut layout);
        let api = khr::external_memory_fd::Device::new(gpu.instance().handle(), device);
        // The queried FD and image must share a memory type. Import consumes only
        // the duplicate FD, and only after vkAllocateMemory succeeds.
        unsafe {
            let image = guard(device.create_image(&info, None)?, |image| {
                device.destroy_image(image, None)
            });
            let requirements = device.get_image_memory_requirements(*image);
            let mut props = vk::MemoryFdPropertiesKHR::default();
            api.get_memory_fd_properties(HANDLE, file.as_raw_fd(), &mut props)?;
            let types = props.memory_type_bits & requirements.memory_type_bits;
            if types == 0 || metadata.len() < requirements.size {
                return Err(format!(
                    "incompatible DMA-BUF memory: {} bytes, need {}, types {types:#x}",
                    metadata.len(),
                    requirements.size
                )
                .into());
            }
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(*image);
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(HANDLE)
                .fd(file.as_raw_fd());
            let allocation = vk::MemoryAllocateInfo::default()
                .allocation_size(requirements.size)
                .memory_type_index(types.trailing_zeros())
                .push_next(&mut dedicated)
                .push_next(&mut import);
            let memory = guard(device.allocate_memory(&allocation, None)?, |memory| {
                device.free_memory(memory, None)
            });
            let _ = file.into_raw_fd();
            device.bind_image_memory(*image, *memory, 0)?;
            Ok(Self {
                device: device.clone(),
                image: ScopeGuard::into_inner(image),
                memory: ScopeGuard::into_inner(memory),
                _attachment: buffer,
            })
        }
    }

    pub(super) fn ownership(
        &self,
        family: u32,
        source: bool,
    ) -> [vk::ImageMemoryBarrier2<'static>; 2] {
        use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
        let (layout, access) = if source {
            (Layout::TRANSFER_SRC_OPTIMAL, Access::TRANSFER_READ)
        } else {
            (Layout::TRANSFER_DST_OPTIMAL, Access::TRANSFER_WRITE)
        };
        let barrier = vk::ImageMemoryBarrier2::default()
            .image(self.image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .level_count(1)
                    .layer_count(1),
            );
        [
            barrier
                .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .dst_queue_family_index(family)
                .old_layout(Layout::GENERAL)
                .new_layout(layout)
                .dst_stage_mask(Stage::COPY)
                .dst_access_mask(access),
            barrier
                .src_queue_family_index(family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .old_layout(layout)
                .new_layout(Layout::GENERAL)
                .src_stage_mask(Stage::COPY)
                .src_access_mask(access),
        ]
    }
}

pub(super) fn verify(gpu: &PhysicalDevice, device: &Device, family: u32) -> Result<(), Error> {
    const W: u32 = 97;
    const H: u32 = 65;
    let path = gpu
        .render_node()?
        .and_then(|node| node.dev_path())
        .ok_or("no DRM render node")?;
    let gbm = GbmDevice::new(File::options().read(true).write(true).open(path)?)?;
    let allocate = || {
        gbm.create_buffer_object_with_modifiers::<()>(
            W,
            H,
            Fourcc::Argb8888,
            [Modifier::Linear].into_iter(),
        )
        .map(|bo| GbmBuffer::from_bo(bo, false))
    };
    let mut input = allocate()?;
    let output = allocate()?;
    let color = |x: u32, y: u32| [x as u8, y as u8, (x ^ y) as u8, 255];
    input.map_mut(0, 0, W, H, |map| {
        let stride = map.stride() as usize;
        for y in 0..H {
            for x in 0..W {
                let start = y as usize * stride + x as usize * 4;
                map.buffer_mut()[start..start + 4].copy_from_slice(&color(x, y));
            }
        }
    })?;
    let src = Imported::new(
        gpu,
        device,
        input.export()?,
        vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::SAMPLED,
    )?;
    let dst = Imported::new(
        gpu,
        device,
        output.export()?,
        vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::COLOR_ATTACHMENT,
    )?;
    let intermediate = allocate()?;
    let bridge = Imported::new(
        gpu,
        device,
        intermediate.export()?,
        vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST,
    )?;
    let layer = vk::ImageSubresourceLayers::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .layer_count(1);
    let region = vk::ImageCopy::default()
        .src_subresource(layer)
        .dst_subresource(layer)
        .extent(vk::Extent3D {
            width: W,
            height: H,
            depth: 1,
        });
    let mut export = vk::ExportSemaphoreCreateInfo::default()
        .handle_types(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    let info = vk::SemaphoreCreateInfo::default().push_next(&mut export);
    let semaphore = || unsafe {
        device
            .create_semaphore(&info, None)
            .map(|sem| guard(sem, |sem| device.destroy_semaphore(sem, None)))
    };
    let releases = [semaphore()?, semaphore()?];
    let api = khr::external_semaphore_fd::Device::new(gpu.instance().handle(), device);
    let mut frames = Frames::new(gpu, device, family, 4)?;
    let mut previous: Option<OwnedFd> = None;
    // CPU mapping ended before submission. Each copy returns both objects to
    // foreign ownership. The next submission acquires the intermediate via sync_file.
    for (index, (src, dst)) in [(&src, &bridge), (&bridge, &dst)].into_iter().enumerate() {
        let slot = frames.begin()?;
        let [acquire_src, release_src] = src.ownership(family, true);
        let [acquire_dst, release_dst] = dst.ownership(family, false);
        let done = &releases[index];
        unsafe {
            let wait = if let Some(fence) = previous.take() {
                api.import_semaphore_fd(
                    &vk::ImportSemaphoreFdInfoKHR::default()
                        .semaphore(slot.acquired)
                        .flags(vk::SemaphoreImportFlags::TEMPORARY)
                        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
                        .fd(fence.as_raw_fd()),
                )?;
                let _ = fence.into_raw_fd();
                Some(
                    vk::SemaphoreSubmitInfo::default()
                        .semaphore(slot.acquired)
                        .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
                )
            } else {
                None
            };
            device.cmd_pipeline_barrier2(
                slot.cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[acquire_src, acquire_dst]),
            );
            device.cmd_copy_image(
                slot.cmd,
                src.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dst.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
            );
            device.cmd_pipeline_barrier2(
                slot.cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[release_src, release_dst]),
            );
            let signal = vk::SemaphoreSubmitInfo::default()
                .semaphore(**done)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
            slot.submit(
                device,
                device.get_device_queue(family, 0),
                wait.as_slice(),
                &[signal],
            )?;
            let fd = api.get_semaphore_fd(
                &vk::SemaphoreGetFdInfoKHR::default()
                    .semaphore(**done)
                    .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD),
            )?;
            // -1 is a valid already-signaled sync_file.
            if fd >= 0 {
                previous = Some(OwnedFd::from_raw_fd(fd));
            }
        }
    }
    if let Some(fence) = previous {
        unsafe {
            let mut poll = libc::pollfd {
                fd: fence.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if libc::poll(&mut poll, 1, 3000) != 1 || poll.revents != libc::POLLIN {
                return Err("DMA-BUF release fence failed".into());
            }
        }
    }
    let valid = output.map(0, 0, W, H, |map| {
        (0..H).all(|y| {
            (0..W).all(|x| {
                let start = (y * map.stride() + x * 4) as usize;
                map.buffer()[start..start + 4] == color(x, y)
            })
        })
    })?;
    if !valid {
        return Err("DMA-BUF round-trip pixel mismatch".into());
    }
    println!("  verified {W}x{H} GBM DMA-BUF copy and sync_file acquire/release");
    Ok(())
}
