use super::{
    Blend, COLOR, Client, Device, Error, PhysicalDevice, Pipeline, Source, TEXTURE_STRIDE, vk,
};
use crate::client_scene::PanelBlur;

mod pyramid;

pub(in crate::vulkan) struct Band {
    pyramid: Option<pyramid::Pyramid>,
    pub(in crate::vulkan) valid: bool,
    // The vertical pass overwrites the raw scene after its last read.
    raw: Source,
    horizontal: Source,
    texture: Pipeline,
    solid: Pipeline,
    filter: Pipeline,
    effect: Pipeline,
}

impl Band {
    pub(in crate::vulkan) fn extent(&self) -> vk::Extent2D {
        self.raw.extent
    }

    pub(in crate::vulkan) fn matches(
        &self,
        size: vk::Extent2D,
        levels: usize,
        height: i32,
    ) -> bool {
        self.extent() == size
            && self
                .pyramid
                .as_ref()
                .map_or(levels == 0, |p| p.matches(levels, height))
    }

    pub(in crate::vulkan) fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        size: vk::Extent2D,
        levels: usize,
        height: i32,
    ) -> Result<Self, Error> {
        let format = vk::Format::R8G8B8A8_UNORM;
        let raw = Source::attachment(gpu, device, size, format)?;
        Ok(Self {
            valid: false,
            texture: Pipeline::sampled(device, format, raw.layout, Blend::Over)?,
            solid: Pipeline::solid(device, format)?,
            effect: Pipeline::panel_effect(device, format, raw.layout)?,
            pyramid: (levels > 0)
                .then(|| pyramid::Pyramid::new(gpu, device, size, levels, height))
                .transpose()?,
            filter: if levels > 0 {
                Pipeline::kawase(device, format, raw.layout)?
            } else {
                Pipeline::gaussian(device, format, raw.layout, Blend::Replace)?
            },
            horizontal: Source::attachment(gpu, device, size, format)?,
            raw,
        })
    }

    pub(super) fn result(&self, panel: &PanelBlur) -> vk::DescriptorSet {
        self.images(panel.effects.len()).0.set
    }

    // Gaussian ends in raw, Kawase preserves raw for its fractional blend.
    // Every subsequent stage exchanges the two image roles.
    fn images(&self, index: usize) -> (&Source, &Source) {
        if index % 2 == usize::from(self.pyramid.is_some()) {
            (&self.raw, &self.horizontal)
        } else {
            (&self.horizontal, &self.raw)
        }
    }

    pub(super) fn sample(&self, panel: &PanelBlur) -> super::Sample {
        let mut extent = self.extent();
        extent.height = panel.height as u32;
        super::Sample {
            bounds: vk::Rect2D::default().extent(extent),
            origin: [0.; 2],
            dx: [1., 0.],
            dy: [0., panel.height as f32 / self.extent().height as f32],
            opacity: 1.,
        }
    }

    pub(super) fn pack(&self, records: &mut [u8], panel: &PanelBlur, heights: &[i32]) {
        let (base, stages) = records.split_at_mut(base_passes(panel) * TEXTURE_STRIDE);
        if let Some(pyramid) = &self.pyramid {
            pyramid.pack(base, panel, heights[0]);
        } else {
            let (horizontal, vertical) = base.split_at_mut(TEXTURE_STRIDE);
            pack(horizontal, self.extent(), panel, None);
            pack(vertical, self.extent(), panel, Some(heights[0]));
        }
        for (i, (record, stage)) in stages
            .chunks_exact_mut(TEXTURE_STRIDE)
            .zip(panel.effects.iter())
            .enumerate()
        {
            use crate::effects::PanelEffect;
            let (params, control) = match stage {
                PanelEffect::Noise(p) => (
                    [p.lightness, panel.output_height as f32, 0., 0.],
                    [8., p.noise * p.opacity_factor, 0., 0.],
                ),
                PanelEffect::Derivative(p) => (
                    [p.operation as f32, panel.output_height as f32, 0., 0.],
                    [6., p.opacity_factor, 0., 0.],
                ),
                PanelEffect::Corner(radii) => (
                    [
                        self.extent().width as f32,
                        panel.height as f32,
                        radii[0],
                        radii[1],
                    ],
                    [7., 0., 0., 0.],
                ),
                PanelEffect::Scale {
                    factor,
                    mode,
                    opacity,
                    compact,
                } => (
                    [
                        *factor as f32,
                        mode.unwrap_or_default() as f32,
                        panel.output_height as f32,
                        f32::from(*compact),
                    ],
                    [if mode.is_some() { 4. } else { 5. }, *opacity, 0., 0.],
                ),
                PanelEffect::Color(p) => (
                    p.color,
                    [0., p.color[3] * p.opacity_factor, p.blend_mode as f32, 0.],
                ),
                PanelEffect::Luminosity(p) => (
                    [
                        p.brightness_shift,
                        p.brightness_multiplicator,
                        p.contrast,
                        p.contrast_center,
                    ],
                    [1., p.opacity_factor, p.saturation_multiplicator, 0.],
                ),
                PanelEffect::RgbToHsl(amount) => ([0.; 4], [2., *amount, 0., 0.]),
                PanelEffect::HslToRgb(amount) => ([0.; 4], [3., *amount, 0., 0.]),
            };
            let radii = if i + 1 == panel.effects.len() {
                panel.radii
            } else {
                [0.; 2]
            };
            super::super::quad::pack(
                record,
                [
                    [
                        self.extent().width as f32,
                        heights[i + 1] as f32,
                        radii[0],
                        radii[1],
                    ],
                    params,
                    control,
                ],
            );
        }
    }

    pub(super) fn record(
        &self,
        device: &Device,
        cmd: vk::CommandBuffer,
        output: vk::Extent2D,
        buffer: vk::Buffer,
        offset: usize,
        desktop: &[Client<'_>],
        panel: &PanelBlur,
        heights: &[i32],
    ) {
        let start = offset - bytes(panel);
        let clip = vk::Rect2D::default().extent(self.extent());
        // Keep the original viewport so clipped windows sample the same texels.
        render(device, cmd, &self.raw, || {
            for (i, layer) in desktop.iter().enumerate() {
                let pipeline = if let Some(source) = layer.source() {
                    self.texture.bind_source(cmd, source.set);
                    &self.texture
                } else {
                    &self.solid
                };
                pipeline.draw(
                    cmd,
                    output,
                    clip,
                    buffer,
                    (offset + i * TEXTURE_STRIDE) as u64,
                    1,
                );
            }
        });
        if let Some(pyramid) = &self.pyramid {
            pyramid.record(
                device,
                cmd,
                &self.filter,
                &self.raw,
                &self.horizontal,
                buffer,
                start,
            );
        } else {
            render(device, cmd, &self.horizontal, || {
                self.filter.bind_source(cmd, self.raw.set);
                self.filter
                    .draw(cmd, self.extent(), clip, buffer, start as u64, 1);
            });
            render(device, cmd, &self.raw, || {
                self.filter.bind_source(cmd, self.horizontal.set);
                self.filter.draw(
                    cmd,
                    self.extent(),
                    clip,
                    buffer,
                    (start + TEXTURE_STRIDE) as u64,
                    1,
                );
            });
        }
        let base = base_passes(panel);
        for i in 0..panel.effects.len() {
            let (input, output) = self.images(i);
            let mut panel_clip = clip;
            panel_clip.extent.height = heights[i + 1] as u32;
            render(device, cmd, output, || {
                self.effect.bind_source(cmd, input.set);
                self.effect.draw(
                    cmd,
                    self.extent(),
                    panel_clip,
                    buffer,
                    (start + (i + base) * TEXTURE_STRIDE) as u64,
                    1,
                );
            });
        }
    }
}

fn base_passes(panel: &PanelBlur) -> usize {
    panel.pyramid().map_or(2, |(levels, _)| 2 * levels)
}

pub(super) fn bytes(panel: &PanelBlur) -> usize {
    (base_passes(panel) + panel.effects.len()) * TEXTURE_STRIDE
}

fn pack(record: &mut [u8], output: vk::Extent2D, panel: &PanelBlur, rows: Option<i32>) {
    let step = panel.radius / 12.;
    let vertical = rows.is_some();
    let h = rows.unwrap_or(output.height as i32) as f32;
    let (bottom, radii, axis) = if vertical {
        (
            2. * h / output.height as f32 - 1.,
            if panel.effects.is_empty() {
                panel.radii
            } else {
                [0.; 2]
            },
            [0., step, 0., 0.],
        )
    } else {
        (1., [0.; 2], [step, 0., 0., 0.])
    };
    super::super::quad::pack(
        record,
        [
            [-1., -1., 1., bottom],
            [
                output.width as f32,
                if vertical { h } else { output.height as f32 },
                radii[0],
                radii[1],
            ],
            axis,
        ],
    );
}

// Each band is wholly regenerated and sampled within the same submission.
fn render(device: &Device, cmd: vk::CommandBuffer, target: &Source, draw: impl FnOnce()) {
    use vk::{AccessFlags2 as Access, ImageLayout as L, PipelineStageFlags2 as Stage};
    let (image, view) = target.attachment_handles();
    let base = vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(COLOR)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
    let begin = base
        .src_stage_mask(Stage::FRAGMENT_SHADER)
        .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .dst_access_mask(Access::COLOR_ATTACHMENT_WRITE)
        .old_layout(L::UNDEFINED)
        .new_layout(L::COLOR_ATTACHMENT_OPTIMAL);
    let end = base
        .src_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .src_access_mask(Access::COLOR_ATTACHMENT_WRITE)
        .dst_stage_mask(Stage::FRAGMENT_SHADER)
        .dst_access_mask(Access::SHADER_SAMPLED_READ)
        .old_layout(L::COLOR_ATTACHMENT_OPTIMAL)
        .new_layout(L::SHADER_READ_ONLY_OPTIMAL);
    let attachment = vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(L::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE);
    unsafe {
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[begin]),
        );
        device.cmd_begin_rendering(
            cmd,
            &vk::RenderingInfo::default()
                .render_area(vk::Rect2D::default().extent(target.extent))
                .layer_count(1)
                .color_attachments(&[attachment]),
        );
        draw();
        device.cmd_end_rendering(cmd);
        device.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().image_memory_barriers(&[end]),
        );
    }
}
