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
    os::fd::{AsRawFd, IntoRawFd, OwnedFd},
};

const HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

#[derive(Clone, Copy)]
pub(super) enum ImageUse {
    CopySource,
    CopyTarget,
    ColorTarget,
    BlitSource,
    Sampled,
}

fn import_format(code: Fourcc, usage: vk::ImageUsageFlags) -> Result<vk::Format, Error> {
    match code {
        Fourcc::Argb8888 | Fourcc::Xrgb8888 => Ok(vk::Format::B8G8R8A8_UNORM),
        // Scanout targets and bridge transfers still have BGRA-specific
        // pipelines. Only sampled client views can use a distinct format.
        Fourcc::Xbgr8888 | Fourcc::Abgr8888 if usage == vk::ImageUsageFlags::SAMPLED => {
            Ok(vk::Format::R8G8B8A8_UNORM)
        }
        _ => Err("unsupported DMA-BUF format for this image usage".into()),
    }
}

fn validate_layout(
    buffer: &Dmabuf,
    max_dimension: u32,
    usage: vk::ImageUsageFlags,
) -> Result<vk::Format, Error> {
    let size = buffer.size();
    if size.w <= 0
        || size.h <= 0
        || buffer.width() > max_dimension
        || buffer.height() > max_dimension
    {
        return Err("DMA-BUF extent outside device limits".into());
    }
    if !buffer.flags().is_empty() {
        return Err("unsupported DMA-BUF flags".into());
    }
    let format = buffer.format();
    let image_format = import_format(format.code, usage)?;
    if format.modifier == Modifier::Invalid {
        return Err("expected an explicit DMA-BUF modifier".into());
    }
    if format.modifier == Modifier::Linear {
        let stride = buffer.strides().next().ok_or("missing linear plane")?;
        if buffer.num_planes() != 1 || u64::from(stride) < u64::from(buffer.width()) * 4 {
            return Err("invalid linear 32-bit plane count or stride".into());
        }
    }
    Ok(image_format)
}

// Dedicated Vulkan imports bind one allocation even when the modifier uses
// auxiliary planes. Never treat distinct allocations as aliases of plane 0.
fn single_allocation(buffer: &Dmabuf) -> Result<(File, u64), Error> {
    let mut handles = buffer.handles();
    let fd = handles
        .next()
        .ok_or("DMA-BUF missing plane 0")?
        .try_clone_to_owned()?;
    let file = File::from(fd);
    let metadata = file.metadata()?;
    if buffer
        .offsets()
        .any(|offset| u64::from(offset) >= metadata.len())
        || buffer.strides().any(|stride| stride == 0)
    {
        return Err("DMA-BUF plane outside allocation or missing pitch".into());
    }
    if buffer.format().modifier == Modifier::Linear {
        let offset = u64::from(buffer.offsets().next().ok_or("missing linear offset")?);
        let stride = u64::from(buffer.strides().next().ok_or("missing linear stride")?);
        let last_row = offset + (u64::from(buffer.height()) - 1) * stride;
        if last_row + u64::from(buffer.width()) * 4 > metadata.len() {
            return Err("linear DMA-BUF exceeds its allocation".into());
        }
    }
    use std::os::unix::fs::MetadataExt;
    for plane in handles {
        let other = File::from(plane.try_clone_to_owned()?).metadata()?;
        if (metadata.dev(), metadata.ino()) != (other.dev(), other.ino()) {
            return Err("disjoint DMA-BUF allocations require separate plane bindings".into());
        }
    }
    Ok((file, metadata.len()))
}

pub(super) struct Imported {
    device: Device,
    pub(super) image: vk::Image,
    pub(super) format: vk::Format,
    pub(super) tiling_features: vk::FormatFeatureFlags,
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
        let format = validate_layout(&buffer, gpu.limits().max_image_dimension2_d, usage)?;
        let modifier = u64::from(buffer.format().modifier);
        let caps = gpu
            .get_format_modifier_properties(format)?
            .into_iter()
            .find(|p| p.drm_format_modifier == modifier)
            .ok_or("unknown modifier for DMA-BUF format")?;
        if buffer.num_planes() != caps.drm_format_modifier_plane_count as usize {
            return Err("DMA-BUF plane count disagrees with modifier".into());
        }
        if usage.contains(vk::ImageUsageFlags::SAMPLED)
            && !caps
                .drm_format_modifier_tiling_features
                .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE)
        {
            return Err("modifier does not support sampling".into());
        }
        if !external_image(gpu, format, modifier, usage)?
            .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        {
            return Err("modifier cannot be imported for requested usage".into());
        }
        let (file, allocation_size) = single_allocation(&buffer)?;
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
            .format(format)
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
            if types == 0 || allocation_size < requirements.size {
                return Err(format!(
                    "incompatible DMA-BUF memory: {} bytes, need {}, types {types:#x}",
                    allocation_size, requirements.size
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
                format,
                tiling_features: caps.drm_format_modifier_tiling_features,
                memory: ScopeGuard::into_inner(memory),
                _attachment: buffer,
            })
        }
    }

    pub(super) fn ownership(
        &self,
        family: u32,
        usage: ImageUse,
    ) -> [vk::ImageMemoryBarrier2<'static>; 2] {
        use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
        let (layout, stage, access) = match usage {
            ImageUse::CopySource => (
                Layout::TRANSFER_SRC_OPTIMAL,
                Stage::COPY,
                Access::TRANSFER_READ,
            ),
            ImageUse::CopyTarget => (
                Layout::TRANSFER_DST_OPTIMAL,
                Stage::COPY,
                Access::TRANSFER_WRITE,
            ),
            ImageUse::ColorTarget => (
                Layout::COLOR_ATTACHMENT_OPTIMAL,
                Stage::COLOR_ATTACHMENT_OUTPUT,
                Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE,
            ),
            ImageUse::BlitSource => (
                Layout::TRANSFER_SRC_OPTIMAL,
                Stage::BLIT,
                Access::TRANSFER_READ,
            ),
            ImageUse::Sampled => (
                Layout::SHADER_READ_ONLY_OPTIMAL,
                Stage::FRAGMENT_SHADER,
                Access::SHADER_SAMPLED_READ,
            ),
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
                .dst_stage_mask(stage)
                .dst_access_mask(access),
            barrier
                .src_queue_family_index(family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .old_layout(layout)
                .new_layout(Layout::GENERAL)
                .src_stage_mask(stage)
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
    let mut frames = Frames::new(gpu, device, family, 4)?;
    let mut previous = None;
    // CPU mapping ended before submission. Each copy returns both objects to
    // foreign ownership. The next submission acquires the intermediate via sync_file.
    for (src, dst) in [(&src, &bridge), (&bridge, &dst)] {
        let slot = frames.begin()?;
        record_copy(
            device,
            family,
            slot.cmd,
            src,
            dst,
            vk::Extent3D {
                width: W,
                height: H,
                depth: 1,
            },
        );
        previous = slot.submit_external(gpu, device, family, previous)?;
    }
    wait_release(previous)?;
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
    verify_sampling(gpu, device, family, &gbm)?;
    verify_fenced_sampling(gpu, device, family, &gbm)
}

fn record_copy(
    device: &Device,
    family: u32,
    cmd: vk::CommandBuffer,
    src: &Imported,
    dst: &Imported,
    extent: vk::Extent3D,
) {
    let layer = vk::ImageSubresourceLayers::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .layer_count(1);
    let region = vk::ImageCopy::default()
        .src_subresource(layer)
        .dst_subresource(layer)
        .extent(extent);
    let [acquire_src, release_src] = src.ownership(family, ImageUse::CopySource);
    let [acquire_dst, release_dst] = dst.ownership(family, ImageUse::CopyTarget);
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[acquire_src, acquire_dst]),
        );
        device.cmd_copy_image(
            cmd,
            src.image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            dst.image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[region],
        );
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[release_src, release_dst]),
        );
    }
}

pub(super) fn wait_release(fence: Option<OwnedFd>) -> Result<(), Error> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    if let Some(fence) = fence {
        let mut fds = [PollFd::new(&fence, PollFlags::IN)];
        let timeout = Timespec {
            tv_sec: 3,
            tv_nsec: 0,
        };
        if poll(&mut fds, Some(&timeout))? != 1 || fds[0].revents() != PollFlags::IN {
            return Err("DMA-BUF release fence failed".into());
        }
    }
    Ok(())
}

fn sample_buffer(gbm: &GbmDevice<File>, format: Fourcc) -> Result<GbmBuffer, Error> {
    use super::offscreen::SIZE;
    let bo = gbm.create_buffer_object_with_modifiers::<()>(
        SIZE.width,
        SIZE.height,
        format,
        [Modifier::Linear].into_iter(),
    )?;
    Ok(GbmBuffer::from_bo(bo, false))
}

fn paint_sample(input: &mut GbmBuffer, format: Fourcc, seed: u8) -> Result<(), Error> {
    use super::offscreen::{self, SIZE};
    input.map_mut(0, 0, SIZE.width, SIZE.height, |map| {
        let stride = map.stride() as usize;
        for y in 0..SIZE.height as usize {
            let start = y * stride;
            let row = &mut map.buffer_mut()[start..start + SIZE.width as usize * 4];
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(&offscreen::pattern(x, y, seed));
                if format == Fourcc::Xrgb8888 {
                    pixel[3] = 0;
                }
            }
        }
    })?;
    Ok(())
}

fn verify_sampling(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    gbm: &GbmDevice<File>,
) -> Result<(), Error> {
    use super::offscreen::{self, SIZE};
    for format in [Fourcc::Xrgb8888, Fourcc::Argb8888] {
        let mut input = sample_buffer(gbm, format)?;
        // One image and descriptor across repeated foreign ownership transfers.
        // The previous read fence is complete before the CPU producer maps again.
        offscreen::verify_imported(gpu, device, family, input.export()?, |frame, release| {
            wait_release(release)?;
            let seed = (frame as u8).wrapping_mul(66) | u8::from(format == Fourcc::Argb8888);
            paint_sample(&mut input, format, seed)?;
            Ok((seed, None))
        })?;
        println!(
            "  verified 4 × {}x{} sampled {format:?} DMA-BUF frames",
            SIZE.width, SIZE.height
        );
    }
    Ok(())
}

fn fenced_buffer(gbm: &GbmDevice<File>, modifier: Modifier) -> Result<Option<Dmabuf>, Error> {
    use super::offscreen::SIZE;
    let bo = match gbm.create_buffer_object_with_modifiers::<()>(
        SIZE.width,
        SIZE.height,
        Fourcc::Argb8888,
        [modifier].into_iter(),
    ) {
        Ok(bo) => bo,
        Err(e) if modifier != Modifier::Linear => {
            eprintln!(
                "  skipped unallocatable fenced modifier {:#018x}: {e}",
                u64::from(modifier)
            );
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    let shared = GbmBuffer::from_bo(bo, false).export()?;
    if shared.format().modifier != modifier {
        return Err("GBM did not allocate the requested fenced layout".into());
    }
    Ok(Some(shared))
}

/// Two logical devices on the same physical GPU keep the producer and
/// consumer on distinct queues. A queue's submission order alone cannot
/// establish visibility between them.
fn verify_fenced_sampling(
    gpu: &PhysicalDevice,
    consumer: &Device,
    family: u32,
    gbm: &GbmDevice<File>,
) -> Result<(), Error> {
    use super::offscreen::{self, SIZE};
    let format = Fourcc::Argb8888;
    let layouts = super::modifiers::fenced(gpu)?;
    super::with_device(
        gpu,
        None,
        super::Probe::DmaBuf,
        |producer, producer_family| {
            // Immutable inputs allow the producer to submit without any host wait
            // or CPU re-map of memory still in use by its prior submission.
            let seeds = [17, 73, 141, 207];
            let mut inputs = Vec::new();
            for seed in seeds {
                let mut input = sample_buffer(gbm, format)?;
                paint_sample(&mut input, format, seed)?;
                inputs.push(Imported::new(
                    gpu,
                    producer,
                    input.export()?,
                    vk::ImageUsageFlags::TRANSFER_SRC,
                )?);
            }
            for modifier in layouts {
                // Only the immutable seed images are CPU mapped. The shared
                // target can have tiling and additional metadata planes.
                let id = u64::from(modifier);
                let Some(shared) = fenced_buffer(gbm, modifier)? else {
                    continue;
                };
                let planes = shared.num_planes();
                let target = Imported::new(
                    gpu,
                    producer,
                    shared.clone(),
                    vk::ImageUsageFlags::TRANSFER_DST,
                )?;
                let mut frames = Frames::new(gpu, producer, producer_family, 4)?;
                let mut acquires = 0;
                let mut releases = 0;
                offscreen::verify_imported(gpu, consumer, family, shared, |frame, release| {
                    releases += usize::from(release.is_some());
                    let slot = frames.begin()?;
                    record_copy(
                        producer,
                        producer_family,
                        slot.cmd,
                        &inputs[frame],
                        &target,
                        SIZE,
                    );
                    let acquire = slot.submit_external(gpu, producer, producer_family, release)?;
                    acquires += usize::from(acquire.is_some());
                    Ok((seeds[frame], acquire))
                })?;
                println!(
                    "  verified 4 sampled frames on separate logical devices with modifier {id:#018x} ({planes} planes): {acquires} acquire FDs, {releases} release FDs returned to producer (remaining exports signaled)"
                );
            }
            Ok(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::allocator::dmabuf::DmabufFlags;

    #[test]
    fn dedicated_import_requires_one_backing_allocation_and_bounded_planes() {
        let file = tempfile::tempfile().unwrap();
        file.set_len(8192).unwrap();
        let other = tempfile::tempfile().unwrap();
        other.set_len(8192).unwrap();
        let valid = |aux: &File, offset, pitch| {
            let mut builder = Dmabuf::builder(
                (32, 32),
                Fourcc::Xrgb8888,
                Modifier::from(0x020000000096bb02u64),
                DmabufFlags::empty(),
            );
            assert!(builder.add_plane(OwnedFd::from(file.try_clone().unwrap()), 0, 128));
            assert!(builder.add_plane(OwnedFd::from(aux.try_clone().unwrap()), offset, pitch));
            single_allocation(&builder.build().unwrap()).is_ok()
        };
        assert!(valid(&file, 4096, 128));
        assert!(!valid(&other, 4096, 128));
        assert!(!valid(&file, 8192, 128));
        assert!(!valid(&file, 4096, 0));

        let mut linear = Dmabuf::builder(
            (32, 32),
            Fourcc::Xrgb8888,
            Modifier::Linear,
            DmabufFlags::empty(),
        );
        assert!(linear.add_plane(OwnedFd::from(file.try_clone().unwrap()), 4097, 128));
        assert!(single_allocation(&linear.build().unwrap()).is_err());
    }

    #[test]
    fn channel_order_is_explicit_and_red_first_is_sampled_only() {
        use vk::ImageUsageFlags as Usage;
        for code in [Fourcc::Xrgb8888, Fourcc::Argb8888] {
            assert_eq!(
                import_format(code, Usage::SAMPLED).unwrap(),
                vk::Format::B8G8R8A8_UNORM
            );
        }
        for code in [Fourcc::Xbgr8888, Fourcc::Abgr8888] {
            assert_eq!(
                import_format(code, Usage::SAMPLED).unwrap(),
                vk::Format::R8G8B8A8_UNORM
            );
            for flags in [
                Usage::TRANSFER_SRC,
                Usage::COLOR_ATTACHMENT,
                Usage::SAMPLED | Usage::TRANSFER_DST,
            ] {
                assert!(import_format(code, flags).is_err());
            }
        }
    }

    #[test]
    fn checks_layout_before_import() {
        let valid = |size, format, modifier, flags, stride| {
            let mut builder = Dmabuf::builder(size, format, modifier, flags);
            builder.add_plane(OwnedFd::from(tempfile::tempfile().unwrap()), 0, stride);
            validate_layout(
                &builder.build().unwrap(),
                4096,
                vk::ImageUsageFlags::SAMPLED,
            )
            .is_ok()
        };
        let linear = Modifier::Linear;
        let plain = DmabufFlags::empty();
        let rgb = Fourcc::Xrgb8888;
        assert!(valid((32, 32), rgb, linear, plain, 128));
        for format in crate::client_scene::SAMPLED_PRIME_FORMATS {
            assert!(valid((31, 32), format, linear, plain, 160));
        }
        assert!(!valid((32, 32), rgb, linear, plain, 127));
        assert!(!valid((32, 0), rgb, linear, plain, 128));
        assert!(!valid((32, 4097), rgb, linear, plain, 128));
        assert!(!valid((32, 32), rgb, linear, DmabufFlags::Y_INVERT, 128));
        assert!(!valid((32, 32), rgb, Modifier::Invalid, plain, 128));
        assert!(!valid((32, 32), Fourcc::Nv12, linear, plain, 128));
    }
}

#[cfg(test)]
pub(crate) fn verify_detached_clients() -> Result<(), Error> {
    use super::{
        Probe,
        offscreen::{self, SIZE},
    };
    use smithay::wayland::dmabuf::get_dmabuf;

    let (gpu, open) = fixture_device()?;
    let gbm = GbmDevice::new(open()?)?;
    let mut layouts = Vec::new();
    let mut seeds = Vec::new();
    for (format, seed) in [(Fourcc::Xrgb8888, 44), (Fourcc::Argb8888, 155)] {
        let mut input = sample_buffer(&gbm, format)?;
        paint_sample(&mut input, format, seed)?;
        layouts.push(input.export()?);
        seeds.push(seed);
    }
    // Initialize tiled buffers on a separate producer before the client sends
    // the PRIME descriptors. This tests Wayland transport, not a wire fence.
    super::with_device(&gpu, None, Probe::DmaBuf, |device, family| {
        for modifier in super::modifiers::fenced(&gpu)? {
            if modifier == Modifier::Linear {
                continue;
            }
            let Some(shared) = fenced_buffer(&gbm, modifier)? else {
                continue;
            };
            let seed = (seeds.len() as u8).wrapping_mul(22) | 1;
            let mut linear = sample_buffer(&gbm, Fourcc::Argb8888)?;
            paint_sample(&mut linear, Fourcc::Argb8888, seed)?;
            let src = Imported::new(
                &gpu,
                device,
                linear.export()?,
                vk::ImageUsageFlags::TRANSFER_SRC,
            )?;
            let dst = Imported::new(
                &gpu,
                device,
                shared.clone(),
                vk::ImageUsageFlags::TRANSFER_DST,
            )?;
            let mut frames = Frames::new(&gpu, device, family, 4)?;
            let slot = frames.begin()?;
            record_copy(device, family, slot.cmd, &src, &dst, SIZE);
            wait_release(slot.submit_external(&gpu, device, family, None)?)?;
            layouts.push(shared);
            seeds.push(seed);
        }
        Ok(())
    })?;
    // Keep metadata only. Holding an extra sender file descriptor during the
    // worker's readback would mask a failure to retain the protocol buffer.
    let expected: Vec<_> = layouts
        .iter()
        .map(|b| {
            (
                b.format(),
                b.offsets().collect::<Vec<_>>(),
                b.strides().collect::<Vec<_>>(),
            )
        })
        .collect();
    let count = layouts.len();
    eprintln!(
        "  checking {count} detached Wayland buffers ({} multi-plane)",
        layouts.iter().filter(|b| b.num_planes() > 1).count()
    );
    // Only this private test socket advertises the fixture layouts. The harness
    // asserts no release before detach, then one release per retired attachment.
    crate::client_sync::tests::with_client_buffers(
        layouts,
        None,
        move |request| {
            let buffer = &request.buffer;
            let valid = buffer.width() == SIZE.width
                && buffer.height() == SIZE.height
                && buffer.flags().is_empty()
                && expected.iter().any(|(format, offsets, strides)| {
                    buffer.format() == *format
                        && buffer.offsets().eq(offsets.iter().copied())
                        && buffer.strides().eq(strides.iter().copied())
                });
            request.finish(valid);
        },
        |held| -> Result<(), Error> {
            let inputs = held
                .iter()
                .map(|buffer| get_dmabuf(buffer).cloned())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "expected DMA-BUF attachment")?;
            assert_eq!(inputs.len(), count);
            // Move only immutable layouts into the render worker; the harness
            // retains protocol buffers until all submitted commands have retired.
            std::thread::spawn(move || {
                super::with_device(&gpu, None, Probe::DmaBuf, |device, family| {
                    for (input, seed) in inputs.into_iter().zip(seeds) {
                        offscreen::verify_imported(&gpu, device, family, input, |_, release| {
                            wait_release(release)?;
                            Ok((seed, None))
                        })?;
                    }
                    Ok(())
                })
                .map_err(|err| err.to_string())
            })
            .join()
            .expect("DMA-BUF render worker")?;
            Ok(())
        },
    )
}

#[cfg(test)]
fn fixture_device() -> Result<(PhysicalDevice, impl Fn() -> Result<File, Error>), Error> {
    use super::{DrmNode, Instance, Version};
    use smithay::backend::drm::NodeType;
    let path = std::env::var_os("STRATA_VULKAN_TEST_RENDER_NODE")
        .ok_or("set STRATA_VULKAN_TEST_RENDER_NODE to a matching render node")?;
    let node = DrmNode::from_path(std::path::Path::new(&path))?;
    if node.ty() != NodeType::Render {
        return Err("explicit fixture requires a render node".into());
    }
    let instance = Instance::new(Version::VERSION_1_3, None)?;
    let gpu = PhysicalDevice::enumerate(&instance)?
        .find(|gpu| gpu.render_node().ok().flatten() == Some(node))
        .ok_or("no matching render device")?;
    let open = move || -> Result<File, Error> {
        let f = File::options().read(true).write(true).open(&path)?;
        if DrmNode::from_file(&f)? != node {
            return Err("unexpected render device".into());
        }
        Ok(f)
    };
    Ok((gpu, open))
}

#[cfg(test)]
pub(crate) fn verify_timeline_client() -> Result<(), Error> {
    verify_timeline_buffer(Fourcc::Argb8888, 93)?;
    verify_timeline_buffer(Fourcc::Xrgb8888, 92)
}

#[cfg(test)]
fn verify_timeline_buffer(format: Fourcc, seed: u8) -> Result<(), Error> {
    use super::Probe;
    use smithay::backend::drm::DrmDeviceFd;
    let (gpu, open) = fixture_device()?;
    let gbm = GbmDevice::new(open()?)?;
    let mut input = sample_buffer(&gbm, format)?;
    paint_sample(&mut input, format, seed)?;
    let layout = input.export()?;
    drop(input);
    let server = DrmDeviceFd::new(OwnedFd::from(open()?).into());
    let client = DrmDeviceFd::new(OwnedFd::from(open()?).into());
    crate::client_sync::tests::with_timeline_buffer(
        server,
        client,
        layout,
        |held, scenes, pending| {
            std::thread::spawn(move || {
                if format == Fourcc::Xrgb8888 {
                    drop(held);
                    super::scanout::verify_client(&gpu, scenes, seed, pending)
                } else {
                    super::with_device(&gpu, None, Probe::DmaBuf, |device, family| {
                        super::offscreen::verify_explicit(&gpu, device, family, held, seed)
                    })
                }
                .map_err(|error| error.to_string())
            })
            .join()
            .expect("explicit buffer worker")
            .map_err(Error::from)
        },
    )
}
