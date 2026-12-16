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
    /// Matching stamp of a successful presentation; never a client pointer.
    pub previous: Option<usize>,
    pub sample: Sample,
    pub upload: Option<smithay::utils::Rectangle<i32, smithay::utils::Buffer>>,
    pub range: std::ops::Range<usize>,
}

/// Map destination edges to the underlying raster, not to the cropped
/// viewport. A rotation is inverted for texture lookup; a reflection is its
/// own inverse. Keep negative origins intact so clipping preserves UV phase.
pub(super) fn shm_sample(layer: &crate::client_scene::SampledLayer) -> Sample {
    use smithay::utils::{Buffer, Point};
    let mapping = if layer.transform.flipped() {
        layer.transform
    } else {
        layer.transform.invert()
    };
    let dimensions = mapping.transform_size(layer.source.size);
    let texel = |x, y| {
        let point: Point<i32, Buffer> = (x, y).into();
        let pos = layer.source.loc + mapping.transform_point_in(point, &dimensions);
        [
            pos.x as f32 / layer.raster.w as f32,
            pos.y as f32 / layer.raster.h as f32,
        ]
    };
    let origin = texel(0, 0);
    let delta = |edge: [f32; 2]| [edge[0] - origin[0], edge[1] - origin[1]];
    let bounds = layer.bounds;
    Sample {
        bounds: vk::Rect2D {
            offset: vk::Offset2D {
                x: bounds.loc.x,
                y: bounds.loc.y,
            },
            extent: vk::Extent2D {
                width: bounds.size.w as u32,
                height: bounds.size.h as u32,
            },
        },
        origin,
        dx: delta(texel(dimensions.w, 0)),
        dy: delta(texel(0, dimensions.h)),
        opacity: layer.opacity,
    }
}

pub(super) enum Client<'a> {
    Prime(&'a Source, &'a [LayerTexture]),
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
        let mut root_sample = Sample {
            bounds: area,
            origin: [0., 1.],
            dx: [1., 0.],
            dy: [0., -1.],
            opacity: 1.,
        };
        let external = !matches!(&client, Some(Client::Shm(_)));
        let (source, uploads, overlays) = match client {
            Some(Client::Prime(source, children)) => {
                // Client rasters start at the top. Trim rounding overhang at
                // the right/bottom rather than stretching the extra texels.
                if source.extent.width < extent.width || source.extent.height < extent.height {
                    return Err("fullscreen image cannot cover the output".into());
                }
                root_sample.origin = [0., 0.];
                root_sample.dx = [extent.width as f32 / source.extent.width as f32, 0.];
                root_sample.dy = [0., extent.height as f32 / source.extent.height as f32];
                (source, children, children)
            }
            Some(Client::Shm(layers)) => {
                let (root, children) = layers.split_first().ok_or("empty SHM scene")?;
                root_sample = root.sample;
                (&root.source, layers, children)
            }
            None => (&self.source, &[][..], &[][..]),
        };
        // The readback or tightly packed uploads occupy the prefix. Instance
        // records occupy a separate, non-overlapping vertex buffer tail.
        let offset = data
            .len()
            .checked_sub(TEXTURE_STRIDE * (1 + overlays.len()))
            .ok_or("missing sample instance")?;
        root_sample.pack(&mut data[offset..offset + TEXTURE_STRIDE], extent);
        for (record, layer) in data[offset + TEXTURE_STRIDE..]
            .chunks_exact_mut(TEXTURE_STRIDE)
            .zip(overlays)
        {
            layer.sample.pack(record, extent);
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
        if external {
            // External PRIME and GLES stage images always need ownership.
            source.prepare(cmd, slot.staging);
        }
        if !uploads.is_empty() {
            // Unchanged staged textures remain in SHADER_READ_ONLY_OPTIMAL.
            for layer in uploads {
                if let Some(rect) = layer.upload {
                    layer.source.prepare_at(
                        cmd,
                        slot.staging,
                        layer.range.start as u64,
                        Some(rect),
                    );
                }
            }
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
