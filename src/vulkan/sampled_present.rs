//! Lossless stage replacement for WSI and shared DRM output images.
//! The stage remains GLES-owned outside one acquired graphics submission.
use super::{
    Error, PhysicalDevice,
    dmabuf::{ImageUse, Imported},
    frames::Slot,
    quad::{Blend, Pipeline, SOLID_STRIDE, Sample, Solid, TEXTURE_STRIDE},
    texture::Source,
    vk,
};
use crate::output_damage::Region;
use smithay::{backend::allocator::dmabuf::Dmabuf, reexports::ash::Device};

pub(super) const COLOR_BYTES: usize = 2 * SOLID_STRIDE;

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

// A window geometry inset can place the surface origin before the output.
// Test both ends in widened arithmetic: extent alone misses a one-pixel gap.
fn covers_output(bounds: vk::Rect2D, extent: vk::Extent2D) -> bool {
    let covers = |start: i32, len: u32, end: u32| {
        start <= 0 && i64::from(start) + i64::from(len) >= i64::from(end)
    };
    covers(bounds.offset.x, bounds.extent.width, extent.width)
        && covers(bounds.offset.y, bounds.extent.height, extent.height)
}

#[test]
fn negative_window_origins_must_cover_both_far_edges() {
    let output = vk::Extent2D {
        width: 1280,
        height: 800,
    };
    let covers = |x, y, width, height| {
        covers_output(
            vk::Rect2D {
                offset: vk::Offset2D { x, y },
                extent: vk::Extent2D { width, height },
            },
            output,
        )
    };
    assert!(covers(0, 0, 1280, 800));
    assert!(covers(-11, -7, 1291, 807));
    assert!(!covers(-11, -7, 1290, 807));
    assert!(!covers(-11, -7, 1291, 806));
    assert!(!covers(1, 0, 1302, 814));
    assert!(!covers(0, 1, 1302, 814));
    assert!(!covers(i32::MIN, 0, i32::MAX as u32, 800));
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
pub(super) fn layer_sample(layer: &crate::client_scene::SampledLayer) -> Sample {
    use smithay::utils::{Buffer, Point};
    let mapping = if layer.transform.flipped() {
        layer.transform
    } else {
        layer.transform.invert()
    };
    let dimensions = mapping.transform_size(layer.source.size);
    let texel = |x, y| {
        let point: Point<f64, Buffer> = (x, y).into();
        let pos = layer.source.loc + mapping.transform_point_in(point, &dimensions);
        [
            pos.x as f32 / layer.raster.w as f32,
            pos.y as f32 / layer.raster.h as f32,
        ]
    };
    let origin = texel(0., 0.);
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
        dx: delta(texel(dimensions.w, 0.)),
        dy: delta(texel(0., dimensions.h)),
        opacity: layer.opacity,
    }
}

mod blur;
pub(super) use blur::Band;
use crate::client_scene::PanelBlur;

pub(super) enum Client<'a> {
    Prime(&'a Source, Sample),
    Wallpaper(&'a Source, Sample, Option<vk::Buffer>),
    Shm(&'a LayerTexture),
    Solid([f32; 4], Sample),
    Backdrop(&'a Band, &'a PanelBlur),
    Gradient(crate::client_scene::PanelGradient),
    Focus(crate::shell_ui::rounded::Rounded, f64),
}

impl Client<'_> {
    pub(super) fn black(size: smithay::utils::Size<i32, smithay::utils::Physical>) -> Self {
        Self::Solid(
            [0., 0., 0., 1.],
            Sample {
                bounds: vk::Rect2D::default().extent(vk::Extent2D {
                    width: size.w as u32,
                    height: size.h as u32,
                }),
                origin: [0.; 2],
                dx: [0.; 2],
                dy: [0.; 2],
                opacity: 1.,
            },
        )
    }

    fn source(&self) -> Option<&Source> {
        match self {
            Self::Prime(source, _) | Self::Wallpaper(source, ..) => Some(source),
            Self::Shm(layer) => Some(&layer.source),
            Self::Solid(..) | Self::Focus(..) | Self::Gradient(_) | Self::Backdrop(..) => None,
        }
    }

    fn sample(&self) -> Option<Sample> {
        match self {
            Self::Prime(_, sample) | Self::Wallpaper(_, sample, _) | Self::Solid(_, sample) => Some(*sample),
            Self::Shm(layer) => Some(layer.sample),
            Self::Backdrop(band, panel) => Some(band.sample(panel)),
            Self::Focus(..) | Self::Gradient(_) => None,
        }
    }

    fn pack(&self, record: &mut [u8], extent: vk::Extent2D) {
        if let Self::Solid(rgba, sample) = self {
            // Keep the full premultiplied color until fragment output rather
            // than rounding it through a staged 8-bit texel before blending.
            Solid {
                bounds: sample.bounds,
                rgba: rgba.map(|channel| channel * sample.opacity),
            }
            .pack(&mut record[..SOLID_STRIDE], extent);
        } else if let Self::Gradient(panel) = self {
            super::quad::pack_gradient(record, extent, *panel);
        } else if let Self::Backdrop(_, panel) = self && panel.popup.is_some() {
            super::quad::pack_crop(record, extent, (0, 0, extent.width as i32, panel.height), panel.radii);
        } else if let Some(sample) = self.sample() {
            sample.pack(record, extent);
        }
    }

    fn prepare(&self, cmd: vk::CommandBuffer, staging: vk::Buffer) {
        match self {
            Self::Prime(source, _) => source.prepare(cmd, staging),
            Self::Wallpaper(source, _, Some(upload)) => source.prepare(cmd, *upload),
            Self::Wallpaper(_, _, None) | Self::Solid(..) | Self::Focus(..) | Self::Gradient(_) | Self::Backdrop(..) => {}
            Self::Shm(layer) => {
                // An unchanged staged texture stays in shader-read layout.
                if let Some(rect) = layer.upload {
                    layer
                        .source
                        .prepare_at(cmd, staging, layer.range.start as u64, Some(rect));
                }
            }
        }
    }
}

pub(super) struct Sampled {
    pipeline: Pipeline,
    over: Pipeline,
    solid: Pipeline,
    gradient: Pipeline,
    crop: Pipeline,
    rounded: Pipeline,
    multiply: Pipeline,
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
            solid: Pipeline::solid(device, format)?,
            gradient: Pipeline::panel_gradient(device, format)?,
            crop: Pipeline::backdrop_crop(device, format, source.layout)?,
            rounded: Pipeline::rounded(device, format)?,
            multiply: Pipeline::solid_blend(device, format, Blend::Multiply)?,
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
        client: Option<&[Client<'_>]>,
        atlas: Option<(&super::atlas::Batch, vk::Buffer)>,
        color: Option<crate::output_color::OutputColor>,
        preserved: bool,
        repair: &[Region],
    ) -> Result<vk::ImageMemoryBarrier2<'static>, Error> {
        use vk::ImageLayout as Layout;
        let extent = self.extent;
        let area = vk::Rect2D::default().extent(extent);
        let staging_buffer = slot.staging;
        let data = slot.mapped()?;
        // The reserved tail keeps adjustment instances clear of SHM uploads.
        let mut adjustments = arrayvec::ArrayVec::<_, 2>::new();
        let mut tail = data.len();
        if let Some(color) = color {
            for (pipeline, ink) in [(&self.multiply, color.gains()), (&self.solid, color.dim())] {
                if let Some(rgba) = ink {
                    tail = tail
                        .checked_sub(SOLID_STRIDE)
                        .ok_or("missing output adjustment")?;
                    Solid { bounds: area, rgba }.pack(&mut data[tail..tail + SOLID_STRIDE], extent);
                    adjustments.push((pipeline, tail as u64));
                }
            }
        }
        let stage = [Client::Prime(
            &self.source,
            Sample {
                bounds: area,
                origin: [0., 1.],
                dx: [1., 0.],
                dy: [0., -1.],
                opacity: 1.,
            },
        )];
        let layers = client.unwrap_or(&stage);
        // The focus outline uses a wider instance and is never sampled by
        // the panel filter. Keep it separate from the desktop records.
        let (layers, focus) = match layers {
            [desktop @ .., Client::Focus(outline, scale)] => {
                let end = tail;
                tail = tail.checked_sub(super::quad::ROUNDED_STRIDE).ok_or("missing focus instance")?;
                super::quad::pack_rounded(*outline, *scale, &mut data[tail..end], extent);
                (desktop, Some(tail as u64))
            }
            _ => (layers, None),
        };
        let root = layers.first().ok_or("empty sampled scene")?;
        let root_sample = root.sample().ok_or("missing opaque backing")?;
        // A rotated source may be narrower than the output; only its mapped
        // destination must cover it. Round-up overhang is clipped, not stretched.
        if !covers_output(root_sample.bounds, extent)
            || root_sample.opacity != 1.
            || matches!(root, Client::Solid(color, _) if color[3] != 1.)
        {
            return Err("fullscreen sample cannot cover the output".into());
        }
        // The readback or tightly packed uploads occupy the prefix. Instance
        // records occupy a separate, non-overlapping vertex buffer tail.
        // The offscreen instances precede the ordinary display list.
        // Both filters read the same original desktop. Neither a gradient
        // nor an earlier composite belongs in the offscreen source list.
        let desktop_end = layers.iter().position(|layer| matches!(layer, Client::Backdrop(..) | Client::Gradient(_)))
            .unwrap_or(layers.len());
        let desktop = &layers[..desktop_end];
        let mut popup = None;
        for layer in &layers[desktop_end..] {
            if let Client::Backdrop(band, panel) = layer && let Some(region) = panel.popup {
                let end = tail;
                tail = tail.checked_sub(TEXTURE_STRIDE).ok_or("missing popup instance")?;
                super::quad::pack_crop(&mut data[tail..end], extent, region.rect, [region.radius; 2]);
                popup = Some((band.result(panel), tail as u64));
            }
        }
        let offset = tail
            .checked_sub(TEXTURE_STRIDE * layers.len())
            .ok_or("missing sample instance")?;
        let mut filter_offset = offset;
        let mut filters = arrayvec::ArrayVec::<_, 2>::new();
        for layer in &layers[desktop_end..] {
            if let Client::Backdrop(band, panel) = layer && !band.valid {
                let end = filter_offset;
                filter_offset = end.checked_sub(blur::bytes(panel)).ok_or("missing filter instances")?;
                let heights = panel.pass_heights();
                band.pack(&mut data[filter_offset..end], panel, &heights);
                filters.push((*band, *panel, filter_offset, heights));
            }
        }
        if let Some((batch, staging)) = atlas {
            if staging == staging_buffer && (client.is_some() || batch.end > filter_offset) {
                return Err("atlas overlaps a client or background instance".into());
            }
        }
        for (record, layer) in data[offset..].chunks_exact_mut(TEXTURE_STRIDE).zip(layers) {
            layer.pack(record, extent);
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
        for layer in layers {
            layer.prepare(cmd, slot.staging);
        }
        if let Some((batch, staging)) = atlas {
            batch.prepare(cmd, staging);
        }
        for (band, panel, start, heights) in filters {
            band.record(device, cmd, extent, slot.staging, offset, start, desktop, panel, &heights);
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
                for (i, layer) in layers.iter().enumerate() {
                    let pipeline = if let Some(source) = layer.source() {
                        let pipeline = if i == 0 { &self.pipeline } else { &self.over };
                        pipeline.bind_source(cmd, source.set);
                        pipeline
                    } else if let Client::Backdrop(band, panel) = layer {
                        if region.loc.y >= panel.height { continue; }
                        let pipeline = if panel.popup.is_some() { &self.crop } else { &self.over };
                        pipeline.bind_source(cmd, band.result(panel));
                        pipeline
                    } else if matches!(layer, Client::Gradient(_)) {
                        &self.gradient
                    } else {
                        // Solid roots are fully opaque: source-over replaces
                        // every repaired pixel on both new and aged images.
                        &self.solid
                    };
                    let record = offset + i * TEXTURE_STRIDE;
                    pipeline.draw(cmd, extent, clip, slot.staging, record as u64, 1);
                }
                if let Some(offset) = focus {
                    self.rounded.draw(cmd, extent, clip, slot.staging, offset, 1);
                }
                if let Some((set, offset)) = popup {
                    self.crop.bind_source(cmd, set);
                    self.crop.draw(cmd, extent, clip, slot.staging, offset, 1);
                }
                if let Some((batch, staging)) = atlas {
                    batch.draw(&self.over, cmd, extent, clip, staging);
                }
                // DamageSet repairs are disjoint. Aged pixels outside these
                // scissors already carry the previous display adjustment.
                for &(pipeline, offset) in &adjustments {
                    pipeline.draw(cmd, extent, clip, slot.staging, offset, 1);
                }
            }
            device.cmd_end_rendering(cmd);
        }
        for source in layers.iter().filter_map(Client::source) {
            source.release(cmd);
        }
        Ok(end)
    }
}
