//! Deterministic dynamic-rendering and host-readback check for the selected graphics queue.
use super::quad::{Pipeline, SOLID_STRIDE, Sample, Solid, TEXTURE_STRIDE};
use super::texture::Source;
use super::{Error, PhysicalDevice, upload, vk};
use gpu_allocator::{
    MemoryLocation,
    vulkan::{AllocationCreateDesc, AllocationScheme},
};
use scopeguard::guard;
use smithay::reexports::ash::Device;
use smithay::{
    reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm::Format},
    wayland::shm::{BufferData, with_buffer_contents},
};
use std::os::fd::OwnedFd;

mod controls;
mod sprites;

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
pub(super) const SIZE: vk::Extent3D = vk::Extent3D {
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

const QUADS: [Solid; 2] = [
    Solid {
        bounds: vk::Rect2D {
            offset: vk::Offset2D { x: 4, y: 5 },
            extent: vk::Extent2D {
                width: 66,
                height: 35,
            },
        },
        rgba: [1., 0., 0., 1.],
    },
    Solid {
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
const SOLID_BYTES: usize = QUADS.len() * SOLID_STRIDE;
const CONTROL_OFFSET: usize = SOLID_BYTES + 2 * TEXTURE_STRIDE;
pub(super) const INSTANCE_BYTES: usize = CONTROL_OFFSET + controls::BYTES_PER_BATCH;

pub(super) struct Scene {
    solids: Pipeline,
    textures: Pipeline,
    controls: Option<Pipeline>,
    sprites: Option<super::atlas::Batch>,
    source: Source,
}

impl Scene {
    pub fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Self, Error> {
        Self::with_source(device, format, Source::new(gpu, device, extent)?)
    }

    fn with_source(device: &Device, format: vk::Format, source: Source) -> Result<Self, Error> {
        Ok(Self {
            solids: Pipeline::solid(device, format)?,
            controls: None,
            sprites: None,
            textures: Pipeline::sampled(device, format, source.layout, super::quad::Blend::Over)?,
            source,
        })
    }
}

pub(super) fn prepare(bytes: &mut [u8], extent: vk::Extent2D) -> &mut [u8] {
    let (pixels, instances) = bytes.split_at_mut(bytes.len() - INSTANCE_BYTES);
    let (solids, textures) = instances[..CONTROL_OFFSET].split_at_mut(SOLID_BYTES);
    for (dst, quad) in solids.chunks_exact_mut(SOLID_STRIDE).zip(&QUADS) {
        quad.pack(dst, extent);
    }
    let (background, overlay) = textures.split_at_mut(TEXTURE_STRIDE);
    Sample {
        bounds: vk::Rect2D::default().extent(extent),
        origin: [0., 0.],
        dx: [1., 0.],
        dy: [0., 1.],
        opacity: 1.,
    }
    .pack(background, extent);
    // Rotate a 15x14 crop clockwise and double it. Scissoring removes the
    // first six destination columns without shifting the source coordinates.
    let width = extent.width as f32;
    let height = extent.height as f32;
    Sample {
        bounds: vk::Rect2D {
            offset: vk::Offset2D { x: 7, y: 21 },
            extent: vk::Extent2D {
                width: 28,
                height: 30,
            },
        },
        origin: [4. / width, 17. / height],
        dx: [0., -14. / height],
        dy: [15. / width, 0.],
        opacity: 0.5,
    }
    .pack(overlay, extent);
    pixels
}

pub(super) fn pattern(x: usize, y: usize, seed: u8) -> [u8; 4] {
    let x = x as u8;
    let y = y as u8;
    let mut bgra = [x.wrapping_mul(2), y.wrapping_mul(3), x ^ y ^ seed, 255];
    if seed & 1 != 0 {
        // Premultiplied ARGB. The other frames exercise XRGB alpha repair.
        bgra = bgra.map(|c| c.div_ceil(2));
    }
    bgra
}

fn reference(x: usize, y: usize, client: Option<[u8; 4]>, seed: u8) -> ([u8; 4], u8) {
    let source = |x, y| client.unwrap_or_else(|| pattern(x, y, seed));
    let mut color = if (31..52).contains(&x) && (16..28).contains(&y) {
        [0, 128, 127, 255]
    } else if (13..70).contains(&x) && (9..40).contains(&y) {
        [0, 0, 255, 255]
    } else {
        source(x, y)
    };
    if (13..35).contains(&x) && (21..51).contains(&y) {
        let src = source(4 + (y - 21) / 2, 16 - (x - 7) / 2);
        for (dst, channel) in color.iter_mut().zip(src) {
            // Premultiplied source-over at half opacity, rounded to UNORM8.
            let sum = u32::from(channel) * 255 + u32::from(*dst) * (510 - u32::from(src[3]));
            *dst = ((sum + 255) / 510) as u8;
        }
        // Fixed-function blending can round the half-opacity source first.
        return (color, 1);
    }
    (color, 0)
}

pub(super) fn verify(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    clients: &[Option<(&WlBuffer, [u8; 4])>],
) -> Result<(), Error> {
    let source = Source::new(gpu, device, EXTENT)?;
    verify_frames(
        gpu,
        device,
        family,
        source,
        Fixture::Texture(clients.len()),
        |frame, dst, _| {
            let seed = (frame as u8).wrapping_mul(67);
            let client = clients[frame];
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
                    format: if seed & 1 == 0 {
                        Format::Xrgb8888
                    } else {
                        Format::Argb8888
                    },
                };
                let mut pool = vec![0; (data.offset + data.height * data.stride) as usize];
                for (y, row) in pool[4..].chunks_exact_mut(data.stride as usize).enumerate() {
                    for (x, pixel) in row[..SIZE.width as usize * 4]
                        .chunks_exact_mut(4)
                        .enumerate()
                    {
                        pixel.copy_from_slice(&pattern(x, y, seed));
                        if data.format == Format::Xrgb8888 {
                            pixel[3] = 0;
                        }
                    }
                }
                unsafe { upload::pack(pool.as_ptr(), pool.len(), data, dst) }?;
            }
            Ok(Prepared::Staged {
                color: client.map(|(_, color)| color),
                seed,
            })
        },
        |_| Ok(()),
    )
}

enum Fixture {
    Texture(usize),
    Controls,
    Atlas(Vec<sprites::Frame>),
}

pub(super) fn verify_atlas(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    glyphs: bool,
) -> Result<(), Error> {
    verify_shell(
        gpu,
        device,
        family,
        Fixture::Atlas(sprites::frames(glyphs)?),
    )
}

pub(super) fn verify_controls(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
) -> Result<(), Error> {
    verify_shell(gpu, device, family, Fixture::Controls)
}

fn verify_shell(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    fixture: Fixture,
) -> Result<(), Error> {
    let source = Source::new(gpu, device, EXTENT)?;
    verify_frames(
        gpu,
        device,
        family,
        source,
        fixture,
        |frame, dst, _| {
            let seed = (frame as u8).wrapping_mul(67);
            for (i, pixel) in dst.chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(&pattern(
                    i % SIZE.width as usize,
                    i / SIZE.width as usize,
                    seed,
                ));
            }
            Ok(Prepared::Staged { color: None, seed })
        },
        |_| Ok(()),
    )
}

const EXTENT: vk::Extent2D = vk::Extent2D {
    width: SIZE.width,
    height: SIZE.height,
};

enum Prepared {
    Staged { color: Option<[u8; 4]>, seed: u8 },
    Imported { seed: u8, acquire: Option<OwnedFd> },
}

pub(super) fn verify_imported(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    buffer: smithay::backend::allocator::dmabuf::Dmabuf,
    mut produce: impl FnMut(usize, Option<OwnedFd>) -> Result<(u8, Option<OwnedFd>), Error>,
) -> Result<(), Error> {
    let source = Source::from_dmabuf(gpu, device, family, buffer, EXTENT)?;
    verify_frames(
        gpu,
        device,
        family,
        source,
        Fixture::Texture(4),
        |frame, _, release| {
            let (seed, acquire) = produce(frame, release)?;
            Ok(Prepared::Imported { seed, acquire })
        },
        |_| Ok(()),
    )
}

#[cfg(test)]
pub(super) fn verify_explicit(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    attachment: smithay::backend::renderer::utils::Buffer,
    seed: u8,
) -> Result<(), Error> {
    let buffer = smithay::wayland::dmabuf::get_dmabuf(&attachment)
        .map_err(|_| "missing explicit PRIME attachment")?
        .clone();
    let source = Source::from_dmabuf(gpu, device, family, buffer, EXTENT)?;
    let mut acquire = attachment.export_acquire_sync_file()?;
    if acquire.is_none() {
        return Err("missing acquire point on explicit attachment".into());
    }
    // Until handoff succeeds, retain the protocol buffer outside verify_frames.
    // Its slots retire first even if submission succeeds but fence export fails.
    let mut held = Some(attachment);
    verify_frames(
        gpu,
        device,
        family,
        source,
        Fixture::Texture(1),
        |_, _, _| {
            Ok(Prepared::Imported {
                seed,
                acquire: acquire.take(),
            })
        },
        |release| {
            let fence = release.map(OwnedFd::try_clone).transpose()?;
            super::explicit::release(held.take().expect("one explicit submission"), fence);
            Ok(())
        },
    )
}

fn verify_frames(
    gpu: &PhysicalDevice,
    device: &Device,
    family: u32,
    source: Source,
    fixture: Fixture,
    mut prepare_pixels: impl FnMut(usize, &mut [u8], Option<OwnedFd>) -> Result<Prepared, Error>,
    mut submitted: impl FnMut(Option<&OwnedFd>) -> Result<(), Error>,
) -> Result<(), Error> {
    let allocator = super::allocator(gpu, device)?;
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(FORMAT)
        .extent(SIZE)
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC);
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
    let mut scene = Scene::with_source(device, FORMAT, source)?;
    let base_bytes = BYTES as usize + INSTANCE_BYTES;
    let (count, extra) = match &fixture {
        Fixture::Texture(count) => (*count, 0),
        Fixture::Controls => {
            scene.controls = Some(Pipeline::rounded(device, FORMAT)?);
            (controls::SCALES.len(), 0)
        }
        Fixture::Atlas(items) => {
            scene.sprites = Some(super::atlas::Batch::default());
            (items.len(), sprites::capacity(items)?)
        }
    };
    let capacity = base_bytes
        .checked_add(extra)
        .ok_or("frame upload size overflow")?;
    let mut frames = super::frames::Frames::new(gpu, device, family, capacity)?;
    let mut release = None;
    for frame in 0..count {
        let slot = frames.begin()?;
        let dst = prepare(&mut slot.mapped()?[..base_bytes], EXTENT);
        let prepared = prepare_pixels(frame, dst, release.take())?;
        let controls =
            if let (Fixture::Controls, Prepared::Staged { seed, .. }) = (&fixture, &prepared) {
                let scale = controls::SCALES[frame];
                controls::pack(slot.mapped()?, scale);
                Some(controls::expected(scale, *seed))
            } else {
                None
            };
        if let (Fixture::Atlas(items), Some(batch)) = (&fixture, &mut scene.sprites) {
            let job = &items[frame];
            // This verifier waits on the previous submission before replacing
            // the batch, so no in-flight command can lose its descriptor set.
            *batch = batch.stage(
                gpu,
                device,
                EXTENT,
                job.pages.iter(),
                255,
                slot.mapped()?,
                base_bytes,
            )?;
            if (batch.uploaded == 0) != job.moved {
                return Err(format!(
                    "unexpected {} uploaded atlas bytes at frame {frame}",
                    batch.uploaded
                )
                .into());
            }
        }
        record(
            device,
            &scene,
            slot.cmd,
            *image,
            *view,
            *buffer,
            slot.staging,
        );
        let (client, seed) = match prepared {
            Prepared::Staged { color, seed } => {
                slot.submit(
                    device,
                    unsafe { device.get_device_queue(family, 0) },
                    &[],
                    &[],
                )?;
                (color, seed)
            }
            Prepared::Imported { seed, acquire } => {
                release = slot.submit_external(gpu, device, family, acquire)?;
                submitted(release.as_ref())?;
                (None, seed)
            }
        };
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
            let (expected, tolerance) = if let Some(controls) = &controls {
                // Fixed-function source-over may round a premultiplied source
                // before blending. Do not change the original texture tolerances.
                let expected = controls.raster[index];
                if controls.matches_quantized(index, pixel) {
                    continue;
                }
                (expected, u8::from(expected != pattern(x, y, seed)))
            } else if let Fixture::Atlas(items) = &fixture {
                items[frame].pixels[index]
            } else {
                reference(x, y, client, seed)
            };
            if pixel
                .iter()
                .zip(expected)
                .any(|(&actual, expected)| actual.abs_diff(expected) > tolerance)
            {
                return Err(format!(
                    "frame {frame}, pixel ({x},{y}) expected {expected:?}, got {pixel:?}"
                )
                .into());
            }
        }
    }
    super::dmabuf::wait_release(release)
}

fn record(
    device: &Device,
    scene: &Scene,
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
    let transition = render(
        device,
        scene,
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
    scene: &Scene,
    staging: vk::Buffer,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    view: vk::ImageView,
    extent: vk::Extent2D,
) -> vk::ImageMemoryBarrier2<'static> {
    use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
    scene.source.prepare(cmd, staging);
    if let Some(sprites) = &scene.sprites {
        sprites.prepare(cmd, staging);
    }
    let transition = vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(COLOR)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
    let begin = transition
        .old_layout(Layout::UNDEFINED)
        .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .new_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
        .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .dst_access_mask(Access::COLOR_ATTACHMENT_WRITE | Access::COLOR_ATTACHMENT_READ);
    let attachment = vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .clear_value(vk::ClearValue {
            color: vk::ClearColorValue { float32: [0.; 4] },
        })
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
        let offset = u64::from(extent.width) * u64::from(extent.height) * 4;
        let background = offset + SOLID_BYTES as u64;
        scene.textures.bind_source(cmd, scene.source.set);
        scene
            .textures
            .draw(cmd, extent, area, staging, background, 1);
        if let Some(pipeline) = &scene.controls {
            pipeline.draw(
                cmd,
                extent,
                clip,
                staging,
                offset + CONTROL_OFFSET as u64,
                controls::COUNT as u32,
            );
        } else if let Some(sprites) = &scene.sprites {
            sprites.draw(&scene.textures, cmd, extent, clip, staging);
        } else {
            scene
                .solids
                .draw(cmd, extent, clip, staging, offset, QUADS.len() as u32);
            scene.textures.bind_source(cmd, scene.source.set);
            scene.textures.draw(
                cmd,
                extent,
                clip,
                staging,
                background + TEXTURE_STRIDE as u64,
                1,
            );
        }
        device.cmd_end_rendering(cmd);
    }
    scene.source.release(cmd);
    transition
        .old_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
        .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .src_access_mask(Access::COLOR_ATTACHMENT_WRITE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_keeps_crop_coordinates_when_clipped() {
        // The left edge is clipped from x=7 to 13. At x=13 the crop starts
        // on source row 13, not 16. Each texel covers two destination pixels.
        assert_eq!(reference(12, 21, None, 0), ([24, 63, 25, 255], 0));
        assert_eq!(reference(13, 21, None, 0), ([4, 20, 132, 255], 1));
        assert_eq!(reference(14, 22, None, 0), ([4, 20, 132, 255], 1));
        assert_eq!(reference(31, 21, None, 0), ([4, 70, 64, 255], 1));
        assert_eq!(reference(35, 21, None, 0), ([0, 128, 127, 255], 0));
        assert_eq!(reference(34, 50, None, 0), ([52, 80, 17, 255], 1));
        assert_eq!(reference(34, 51, None, 0), ([68, 153, 17, 255], 0));
    }

    #[test]
    fn alternating_uploads_change_each_reused_slot() {
        let samples = [0, 67, 134, 201].map(|seed| pattern(82, 57, seed));
        assert_eq!(samples.map(|pixel| pixel[3]), [255, 128, 255, 128]);
        assert_ne!(samples[0], samples[2]);
        assert_ne!(samples[1], samples[3]);
        for pixel in samples {
            assert!(pixel[..3].iter().all(|&c| c <= pixel[3]));
        }
    }

    #[test]
    fn opacity_scales_premultiplied_color_and_alpha_once() {
        let argb = Some([20, 40, 80, 128]);
        assert_eq!(reference(12, 21, argb, 0), ([20, 40, 80, 128], 0));
        assert_eq!(reference(13, 21, argb, 0), ([10, 20, 231, 255], 1));
        assert_eq!(reference(31, 21, argb, 0), ([10, 116, 135, 255], 1));
        assert_eq!(reference(34, 50, argb, 0), ([25, 50, 100, 160], 1));
    }

    #[test]
    fn instance_records_do_not_overwrite_shm_bytes() {
        let extent = vk::Extent2D {
            width: 96,
            height: 64,
        };
        let mut slot = vec![0xa5; BYTES as usize + INSTANCE_BYTES];
        let pixels = prepare(&mut slot, extent);
        assert_eq!(pixels.len(), BYTES as usize);
        assert!(pixels.iter().all(|&byte| byte == 0xa5));
        let tex = &slot[BYTES as usize + SOLID_BYTES..];
        let read = |i: usize| f32::from_ne_bytes(tex[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([read(0), read(1), read(2), read(3)], [-1., -1., 1., 1.]);
        assert_eq!(read(10), 1.);
        assert_eq!(
            [read(16), read(17), read(18), read(19)],
            [4. / 96., 17. / 64., 0., -14. / 64.]
        );
        assert_eq!(
            [read(20), read(21), read(22), read(23)],
            [15. / 96., 0., 0.5, 0.]
        );
    }
}
