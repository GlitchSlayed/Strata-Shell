//! Deterministic dynamic-rendering and host-readback check for the selected graphics queue.
use super::solid::{self, Quad, Solids};
use super::{Error, PhysicalDevice, upload, vk};
use gpu_allocator::{
    MemoryLocation,
    vulkan::{AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc},
};
use scopeguard::guard;
use smithay::reexports::ash::Device;
use smithay::{
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm::Format},
    wayland::shm::{BufferData, with_buffer_contents},
};

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
const SIZE: vk::Extent3D = vk::Extent3D {
    width: 96,
    height: 64,
    depth: 1,
};
const BYTES: u64 = SIZE.width as u64 * SIZE.height as u64 * 4;
const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

const QUADS: [Quad; 2] = [
    Quad {
        bounds: vk::Rect2D {
            offset: vk::Offset2D { x: 4, y: 5 },
            extent: vk::Extent2D {
                width: 66,
                height: 35,
            },
        },
        rgba: [1., 0., 0., 1.],
    },
    Quad {
        bounds: vk::Rect2D {
            offset: vk::Offset2D { x: 31, y: 16 },
            extent: vk::Extent2D {
                width: 21,
                height: 12,
            },
        },
        rgba: [0., 128. / 255., 0., 128. / 255.],
    },
];
pub(super) const INSTANCE_BYTES: usize = QUADS.len() * solid::STRIDE;

pub(super) fn prepare(bytes: &mut [u8], extent: vk::Extent2D) -> &mut [u8] {
    let (pixels, instances) = bytes.split_at_mut(bytes.len() - INSTANCE_BYTES);
    solid::pack(instances, extent, &QUADS);
    pixels
}

pub(super) fn verify(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    clients: &[Option<(&WlBuffer, [u8; 4])>],
) -> Result<(), Error> {
    let allocator = Allocator::new(&AllocatorCreateDesc {
        instance: gpu.instance().handle().clone(),
        device: device.clone(),
        physical_device: gpu.handle(),
        debug_settings: Default::default(),
        buffer_device_address: false,
        allocation_sizes: Default::default(),
    })?;
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(FORMAT)
        .extent(SIZE)
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .usage(
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
        );
    let buffer_info = vk::BufferCreateInfo::default()
        .size(BYTES)
        .usage(vk::BufferUsageFlags::TRANSFER_DST);

    // The device owns both handles. Dedicated allocations stay alive until the bound
    // objects are destroyed, including on partial initialization failures.
    let mut resources = guard((allocator, Vec::new()), |(mut allocator, allocations)| {
        for allocation in allocations {
            if let Err(error) = allocator.free(allocation) {
                eprintln!("Vulkan allocation cleanup failed: {error}");
            }
        }
    });
    let image = guard(
        unsafe { device.create_image(&image_info, None)? },
        |image| unsafe { device.destroy_image(image, None) },
    );
    let buffer = guard(
        unsafe { device.create_buffer(&buffer_info, None)? },
        |buffer| unsafe { device.destroy_buffer(buffer, None) },
    );
    let image_memory = resources.0.allocate(&AllocationCreateDesc {
        name: "offscreen color",
        requirements: unsafe { device.get_image_memory_requirements(*image) },
        location: MemoryLocation::GpuOnly,
        linear: false,
        allocation_scheme: AllocationScheme::DedicatedImage(*image),
    })?;
    resources.1.push(image_memory);
    let buffer_memory = resources.0.allocate(&AllocationCreateDesc {
        name: "readback",
        requirements: unsafe { device.get_buffer_memory_requirements(*buffer) },
        location: MemoryLocation::GpuToCpu,
        linear: true,
        allocation_scheme: AllocationScheme::DedicatedBuffer(*buffer),
    })?;
    resources.1.push(buffer_memory);
    let allocations = &resources.1;
    let readback = &allocations[1];
    unsafe {
        device.bind_image_memory(*image, allocations[0].memory(), allocations[0].offset())?;
        device.bind_buffer_memory(*buffer, readback.memory(), readback.offset())?;
    }
    let view_info = vk::ImageViewCreateInfo::default()
        .image(*image)
        .format(FORMAT)
        .view_type(vk::ImageViewType::TYPE_2D)
        .subresource_range(COLOR);
    let view = guard(
        unsafe { device.create_image_view(&view_info, None)? },
        |view| unsafe { device.destroy_image_view(view, None) },
    );
    let solids = Solids::new(device, FORMAT)?;
    let mut frames =
        super::frames::Frames::new(gpu, device, family, BYTES as usize + INSTANCE_BYTES)?;
    for &client in clients {
        let slot = frames.begin()?;
        let dst = prepare(
            slot.mapped()?,
            vk::Extent2D {
                width: SIZE.width,
                height: SIZE.height,
            },
        );
        if let Some((buffer, _)) = client {
            with_buffer_contents(buffer, |ptr, len, data| {
                if data.width != SIZE.width as i32 || data.height != SIZE.height as i32 {
                    return Err("unexpected client verification extent".into());
                }
                unsafe { upload::pack(ptr, len, data, dst) }
            })??;
        } else {
            let data = BufferData {
                width: SIZE.width as i32,
                height: SIZE.height as i32,
                offset: 4,
                stride: SIZE.width as i32 * 4 + 8,
                format: Format::Xrgb8888,
            };
            let mut pool = vec![0; (data.offset + data.height * data.stride) as usize];
            for row in pool[4..].chunks_exact_mut(data.stride as usize) {
                for pixel in row[..SIZE.width as usize * 4].chunks_exact_mut(4) {
                    pixel[0] = 255;
                }
            }
            unsafe { upload::pack(pool.as_ptr(), pool.len(), data, dst) }?;
        }
        record(
            device,
            &solids,
            slot.cmd,
            *image,
            *view,
            *buffer,
            slot.staging,
        );
        slot.submit(
            device,
            unsafe { device.get_device_queue(family, 0) },
            &[],
            &[],
        )?;
        // The verifier shares one destination and checks every result before overwriting it.
        slot.wait(device)?;
        unsafe {
            if !readback
                .memory_properties()
                .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
            {
                device.invalidate_mapped_memory_ranges(&[vk::MappedMemoryRange::default()
                    .memory(readback.memory())
                    .offset(0)
                    .size(vk::WHOLE_SIZE)])?;
            }
        }
        let pixels = readback
            .mapped_slice()
            .ok_or("readback memory is unmapped")?;
        for (index, pixel) in pixels[..BYTES as usize].chunks_exact(4).enumerate() {
            let x = index % SIZE.width as usize;
            let y = index / SIZE.width as usize;
            let expected = if (31..52).contains(&x) && (16..28).contains(&y) {
                [0, 128, 127, 255]
            } else if (13..70).contains(&x) && (9..40).contains(&y) {
                [0, 0, 255, 255]
            } else {
                client.map_or([255, 0, 0, 255], |(_, color)| color)
            };
            if pixel != expected {
                return Err(format!("pixel ({x},{y}) expected {expected:?}, got {pixel:?}").into());
            }
        }
    }
    Ok(())
}

fn record(
    device: &Device,
    solids: &Solids,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    view: vk::ImageView,
    buffer: vk::Buffer,
    staging: vk::Buffer,
) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    let region = vk::BufferImageCopy::default()
        .image_extent(SIZE)
        .image_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1),
        );
    upload_image(device, cmd, staging, image, SIZE);
    let transition = render(
        device,
        solids,
        staging,
        cmd,
        image,
        view,
        vk::Extent2D {
            width: SIZE.width,
            height: SIZE.height,
        },
    );
    let copy = transition
        .new_layout(Layout::TRANSFER_SRC_OPTIMAL)
        .dst_stage_mask(Stage::COPY)
        .dst_access_mask(Access::TRANSFER_READ);
    let host = vk::MemoryBarrier2::default()
        .src_stage_mask(Stage::COPY)
        .src_access_mask(Access::TRANSFER_WRITE)
        .dst_stage_mask(Stage::HOST)
        .dst_access_mask(Access::HOST_READ);
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[copy]),
        );
        device.cmd_copy_image_to_buffer(
            cmd,
            image,
            Layout::TRANSFER_SRC_OPTIMAL,
            buffer,
            &[region],
        );
        device.cmd_pipeline_barrier2(cmd, &vk::DependencyInfo::default().memory_barriers(&[host]));
    }
}

pub(super) fn render(
    device: &Device,
    solids: &Solids,
    staging: vk::Buffer,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    view: vk::ImageView,
    extent: vk::Extent2D,
) -> vk::ImageMemoryBarrier2<'static> {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    let transition = vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(COLOR)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
    let begin = transition
        .old_layout(Layout::TRANSFER_DST_OPTIMAL)
        .src_stage_mask(Stage::COPY)
        .src_access_mask(Access::TRANSFER_WRITE)
        .new_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
        .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .dst_access_mask(Access::COLOR_ATTACHMENT_WRITE | Access::COLOR_ATTACHMENT_READ);
    let attachment = vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::STORE);
    let area = vk::Rect2D::default().extent(extent);
    let clip = vk::Rect2D {
        offset: vk::Offset2D { x: 13, y: 9 },
        extent: vk::Extent2D {
            width: extent.width - 13,
            height: extent.height - 9,
        },
    };
    // All commands use one graphics family. The view and attachment cover the same single color layer.
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[begin]),
        );
        device.cmd_begin_rendering(
            cmd,
            &vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1)
                .color_attachments(&[attachment]),
        );
        solids.draw(
            cmd,
            extent,
            clip,
            staging,
            u64::from(extent.width) * u64::from(extent.height) * 4,
            QUADS.len() as u32,
        );
        device.cmd_end_rendering(cmd);
    }
    transition
        .old_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
        .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .src_access_mask(Access::COLOR_ATTACHMENT_WRITE)
}

pub(super) fn upload_image(
    device: &Device,
    cmd: vk::CommandBuffer,
    staging: vk::Buffer,
    image: vk::Image,
    size: vk::Extent3D,
) {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    let region = vk::BufferImageCopy::default()
        .image_extent(size)
        .image_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1),
        );
    let upload = vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(COLOR)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .src_stage_mask(Stage::COPY)
        .new_layout(Layout::TRANSFER_DST_OPTIMAL)
        .dst_stage_mask(Stage::COPY)
        .dst_access_mask(Access::TRANSFER_WRITE);
    // Host writes are flushed before queue submission. The staging buffer stays
    // bound until the submission fence protects both the transfer and readback.
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[upload]),
        );
        device.cmd_copy_buffer_to_image(
            cmd,
            staging,
            image,
            Layout::TRANSFER_DST_OPTIMAL,
            &[region],
        );
    }
}
