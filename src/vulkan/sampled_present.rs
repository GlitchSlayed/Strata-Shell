//! Lossless stage replacement for WSI and shared DRM output images.
//! The stage remains GLES-owned outside one acquired graphics submission.
use super::{
    Error, PhysicalDevice,
    dmabuf::{ImageUse, Imported},
    frames::Slot,
    quad::{Blend, Pipeline, Sample, TEXTURE_STRIDE},
    texture::Source,
    vk,
};
use crate::output_damage::Region;
use smithay::{backend::allocator::dmabuf::Dmabuf, reexports::ash::Device};

pub(super) const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// WSI and DRM have different ownership and return layouts. Only swapchain
/// images can use PRESENT_SRC_KHR. External images always return to FOREIGN.
pub(super) enum Destination<'a> {
    Swapchain(vk::Image),
    Shared(&'a Imported, u32),
}

impl Destination<'_> {
    fn barriers(self, preserved: bool) -> [vk::ImageMemoryBarrier2<'static>; 2] {
        use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
        let image = match self {
            Self::Shared(image, family) => return image.ownership(family, ImageUse::ColorTarget),
            Self::Swapchain(image) => image,
        };
        let dest = vk::ImageMemoryBarrier2::default()
            .image(image)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .subresource_range(COLOR);
        let begin = dest
            .old_layout(if preserved {
                Layout::PRESENT_SRC_KHR
            } else {
                Layout::UNDEFINED
            })
            .new_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
            .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE);
        let end = dest
            .old_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
            .new_layout(Layout::PRESENT_SRC_KHR)
            .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
            .src_access_mask(Access::COLOR_ATTACHMENT_WRITE);
        [begin, end]
    }
}

pub(super) struct LayerTexture {
    pub source: Source,
    pub position: vk::Offset2D,
    pub range: std::ops::Range<usize>,
}

pub(super) enum Client<'a> {
    Prime(&'a Source),
    Shm(&'a [LayerTexture]),
}

pub(super) struct Sampled {
    pipeline: Pipeline,
    over: Pipeline,
    source: Source,
    extent: vk::Extent2D,
}

impl Sampled {
    pub fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        stage: Dmabuf,
        format: vk::Format,
        extent: vk::Extent2D,
    ) -> Result<Self, Error> {
        let source = Source::from_dmabuf(gpu, device, family, stage, extent)?;
        // Each repair must replace the full RGBA value, not source-over it onto
        // stale pixels from the previous use of this swapchain image.
        let pipeline = Pipeline::sampled(device, format, source.layout, Blend::Replace)?;
        let over = Pipeline::sampled(device, format, source.layout, Blend::Over)?;
        Ok(Self {
            pipeline,
            over,
            source,
            extent,
        })
    }

    pub fn record(
        &self,
        device: &Device,
        slot: &mut Slot,
        target: Destination<'_>,
        view: vk::ImageView,
        client: Option<Client<'_>>,
        preserved: bool,
        repair: &[Region],
    ) -> Result<vk::ImageMemoryBarrier2<'static>, Error> {
        use vk::ImageLayout as Layout;
        let extent = self.extent;
        let area = vk::Rect2D::default().extent(extent);
        let data = slot.mapped()?;
        let (client, overlays) = match client {
            Some(Client::Prime(source)) => (Some(source), &[][..]),
            Some(Client::Shm(layers)) => {
                let (root, children) = layers.split_first().ok_or("empty SHM scene")?;
                (Some(&root.source), children)
            }
            None => (None, &[][..]),
        };
        // The readback or tightly packed uploads occupy the prefix. Instance
        // records occupy a separate, non-overlapping vertex buffer tail.
        let offset = data
            .len()
            .checked_sub(TEXTURE_STRIDE * (1 + overlays.len()))
            .ok_or("missing sample instance")?;
        // Wayland buffers start at the top. With fractional output scale the
        // configured logical width can imply an extra physical column or row.
        // Preserve the 1:1 texel phase, cutting only the right/bottom overhang.
        let (source, origin, dx, dy) = if let Some(client) = client {
            if client.extent.width < extent.width || client.extent.height < extent.height {
                return Err("fullscreen image cannot cover the output".into());
            }
            let u = extent.width as f32 / client.extent.width as f32;
            let v = extent.height as f32 / client.extent.height as f32;
            (client, [0., 0.], [u, 0.], [0., v])
        } else {
            (&self.source, [0., 1.], [1., 0.], [0., -1.])
        };
        Sample {
            bounds: area,
            origin,
            dx,
            dy,
            opacity: 1.,
        }
        .pack(&mut data[offset..offset + TEXTURE_STRIDE], extent);
        for (record, layer) in data[offset + TEXTURE_STRIDE..]
            .chunks_exact_mut(TEXTURE_STRIDE)
            .zip(overlays)
        {
            // Keep the full translated rectangle, including negative origins:
            // the scissor clips it without stretching the surviving texels.
            Sample {
                bounds: vk::Rect2D {
                    offset: layer.position,
                    extent: layer.source.extent,
                },
                origin: [0., 0.],
                dx: [1., 0.],
                dy: [0., 1.],
                opacity: 1.,
            }
            .pack(record, extent);
        }
        let cmd = slot.cmd;
        let [begin, end] = target.barriers(preserved);
        let attachment = vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(if preserved {
                vk::AttachmentLoadOp::LOAD
            } else {
                vk::AttachmentLoadOp::CLEAR
            })
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue { float32: [0.; 4] },
            })
            .store_op(vk::AttachmentStoreOp::STORE);
        source.prepare(cmd, slot.staging);
        for layer in overlays {
            layer
                .source
                .prepare_at(cmd, slot.staging, layer.range.start as u64);
        }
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
            for region in repair {
                let clip = vk::Rect2D::default()
                    .offset(vk::Offset2D {
                        x: region.loc.x,
                        y: region.loc.y,
                    })
                    .extent(vk::Extent2D {
                        width: region.size.w as u32,
                        height: region.size.h as u32,
                    });
                self.pipeline.bind_source(cmd, source.set);
                self.pipeline
                    .draw(cmd, extent, clip, slot.staging, offset as u64, 1);
                for (i, layer) in overlays.iter().enumerate() {
                    self.over.bind_source(cmd, layer.source.set);
                    let record = offset + (1 + i) * TEXTURE_STRIDE;
                    self.over
                        .draw(cmd, extent, clip, slot.staging, record as u64, 1);
                }
            }
            device.cmd_end_rendering(cmd);
        }
        source.release(cmd);
        Ok(end)
    }
}
