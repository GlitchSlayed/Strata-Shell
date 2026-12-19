use super::{
    Blend, COLOR, Client, Device, Error, PhysicalDevice, Pipeline, Source, TEXTURE_STRIDE, vk,
};
use crate::client_scene::PanelBlur;

mod overlay;
mod pyramid;

pub(in crate::vulkan) struct Band {
    overlays: overlay::Overlays,
    pyramid: Option<pyramid::Pyramid>,
    glass: Option<Pipeline>,
    wave: Option<(Source, Pipeline)>,
    pub(in crate::vulkan) wave_ready: bool,
    pub(in crate::vulkan) valid: bool,
    // The vertical pass overwrites the raw scene after its last read.
    raw: Source,
    horizontal: Source,
    texture: Pipeline,
    solid: Pipeline,
    gaussian: Option<Pipeline>,
    effect: Pipeline,
}

impl Band {
    pub(in crate::vulkan) fn extent(&self) -> vk::Extent2D {
        self.raw.extent
    }

    pub(in crate::vulkan) fn matches(
        &self,
        size: vk::Extent2D,
        levels: Option<usize>,
        panel: &PanelBlur,
    ) -> bool {
        self.extent() == size
            && self.glass.is_some() == panel.has_refraction()
            && self.wave.is_some() == panel.first_wave().is_some()
            && self.gaussian.is_some() == panel.pyramid().is_none()
            && match (&self.pyramid, levels) {
                (Some(p), Some(count)) => p.matches(count, panel),
                (None, None) => true,
                _ => false,
            }
    }

    pub(in crate::vulkan) fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        size: vk::Extent2D,
        levels: Option<usize>,
        panel: &PanelBlur,
    ) -> Result<Self, Error> {
        let format = vk::Format::R8G8B8A8_UNORM;
        let raw = Source::attachment(gpu, device, size, format)?;
        Ok(Self {
            overlays: Default::default(),
            valid: false,
            glass: panel.has_refraction().then(|| Pipeline::refraction(device, format, raw.layout)).transpose()?,
            wave_ready: false,
            wave: if panel.first_wave().is_some() {
                Some((
                    Source::attachment(gpu, device, size, format)?,
                    Pipeline::wave(device, format, raw.layout)?,
                ))
            } else {
                None
            },
            texture: Pipeline::sampled(device, format, raw.layout, Blend::Over)?,
            solid: Pipeline::solid(device, format)?,
            effect: Pipeline::panel_effect(device, format, raw.layout)?,
            pyramid: levels
                .map(|count| pyramid::Pyramid::new(gpu, device, size, count, panel, raw.layout))
                .transpose()?,
            gaussian: panel
                .pyramid()
                .is_none()
                .then(|| Pipeline::gaussian(device, format, raw.layout, Blend::Replace))
                .transpose()?,
            horizontal: Source::attachment(gpu, device, size, format)?,
            raw,
        })
    }

    pub(in crate::vulkan) fn update_overlays(
        &mut self,
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        panel: &PanelBlur,
    ) -> Result<(), Error> {
        self.overlays.update(gpu, device, family, panel)
    }

    pub(in crate::vulkan) fn presented(&mut self, panel: &PanelBlur) {
        self.overlays.presented();
        self.valid = true;
        self.wave_ready = panel.first_wave().is_some();
    }

    pub(super) fn result(&self, panel: &PanelBlur) -> vk::DescriptorSet {
        self.images(panel.effects.len()).0.set
    }

    // Gaussian ends in raw, Kawase preserves raw for its fractional blend.
    // Every subsequent stage exchanges the two image roles.
    fn images(&self, index: usize) -> (&Source, &Source) {
        if index % 2 == usize::from(self.gaussian.is_none()) {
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
        if self.gaussian.is_none() {
            self.pyramid.as_ref().unwrap().pack(
                base,
                panel,
                heights[0],
                None,
                panel.effects.is_empty(),
            );
        } else {
            let (horizontal, vertical) = base.split_at_mut(TEXTURE_STRIDE);
            pack(horizontal, self.extent(), panel, None);
            pack(vertical, self.extent(), panel, Some(heights[0]));
        }
        let mut remaining = stages;
        let mut motion = panel.motion.iter();
        for (i, stage) in panel.effects.iter().enumerate() {
            use crate::effects::PanelEffect;
            let (record, rest) = remaining.split_at_mut(stage_bytes(stage));
            remaining = rest;
            let (params, control) = match stage {
                PanelEffect::Image {
                    config,
                    scale,
                    decoded: Some(image),
                } => (
                    [
                        image.0.original[0],
                        image.0.original[1],
                        panel.output_height as f32,
                        *scale,
                    ],
                    [
                        9.,
                        config.blend * config.opacity_factor,
                        config.blend_mode as f32,
                        config.image_mode as f32,
                    ],
                ),
                PanelEffect::Image { decoded: None, .. } => ([0.; 4], [10., 0., 0., 0.]),
                PanelEffect::Refraction(p, scale) => {
                    let width = self.extent().width as f32;
                    let height = panel.height as f32;
                    let limit = (width.min(height) * 0.5).max(1.);
                    let edge = |v: f32| (v * scale).min(limit);
                    let mask = if i + 1 == panel.effects.len() { panel.filter_radii() } else { [0.; 2] };
                    let flag = |v: bool| if v { 1. } else { 0. };
                    super::super::quad::pack(record, [
                        [width, height, mask[0], mask[1]],
                        [edge(p.corner_radius), flag(p.corners_top), flag(p.corners_bottom), *scale],
                        [edge(p.edge_size), p.rim_width, edge(p.reach), p.falloff],
                        [p.strength, p.refraction_style, p.rgb_fringing, p.backdrop_zoom],
                        [p.gloss, (p.fresnel_angle + 90.).to_radians(), p.fresnel_width, flag(p.fresnel_two_sided)],
                        [p.specular_strength, p.edge_shadow, p.edge_glow, p.shadow],
                        p.tint_color,
                        [p.tint, p.opacity_factor, p.texture_repeat as f32, PanelBlur::SNELL_BOUND],
                    ]);
                    continue;
                }
                PanelEffect::Wave(p) => {
                    let &(phase, extent) = motion.next().unwrap();
                    let radii = if i + 1 == panel.effects.len() {
                        panel.filter_radii()
                    } else {
                        [0.; 2]
                    };
                    super::super::quad::pack(
                        record,
                        [
                            [
                                self.extent().width as f32,
                                panel.height as f32,
                                radii[0],
                                radii[1],
                            ],
                            [
                                p.frequency / 100.,
                                p.amplitude / 100.,
                                p.octaves as f32,
                                p.vapor_octaves as f32,
                            ],
                            [p.vapor_speed, p.zoom, p.grain / 100., p.dispersion / 100.],
                            [p.saturation, p.brightness, phase, extent],
                        ],
                    );
                    continue;
                }
                PanelEffect::Kawase(p) => {
                    self.pyramid.as_ref().unwrap().pack(
                        record,
                        panel,
                        heights[i + 1],
                        Some(p),
                        i + 1 == panel.effects.len(),
                    );
                    continue;
                }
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
                panel.filter_radii()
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
        // Preserve the input to the first wave across animation ticks.
        self.overlays.prepare(cmd);
        let first = panel.first_wave();
        let image = |index| {
            if first == Some(index) {
                &self.wave.as_ref().unwrap().0
            } else {
                self.images(index).0
            }
        };
        if !self.wave_ready {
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
            if let Some((count, _)) = panel.pyramid() {
                self.pyramid.as_ref().unwrap().record(
                    device,
                    cmd,
                    count,
                    &self.raw,
                    image(0),
                    buffer,
                    start,
                );
            } else {
                let filter = self.gaussian.as_ref().unwrap();
                render(device, cmd, &self.horizontal, || {
                    filter.bind_source(cmd, self.raw.set);
                    filter.draw(cmd, self.extent(), clip, buffer, start as u64, 1);
                });
                render(device, cmd, image(0), || {
                    filter.bind_source(cmd, self.horizontal.set);
                    filter.draw(
                        cmd,
                        self.extent(),
                        clip,
                        buffer,
                        (start + TEXTURE_STRIDE) as u64,
                        1,
                    );
                });
            }
        }
        let mut cursor = start + base_passes(panel) * TEXTURE_STRIDE;
        for (i, stage) in panel.effects.iter().enumerate() {
            let (input, output) = (image(i), image(i + 1));
            let stage_offset = cursor;
            cursor += stage_bytes(stage);
            if self.wave_ready && first.is_some_and(|first| i < first) {
                continue;
            }
            if let crate::effects::PanelEffect::Kawase(p) = stage {
                self.pyramid.as_ref().unwrap().record(
                    device,
                    cmd,
                    p.levels,
                    input,
                    output,
                    buffer,
                    stage_offset,
                );
                continue;
            }
            let mut panel_clip = clip;
            panel_clip.extent.height = heights[i + 1] as u32;
            render(device, cmd, output, || {
                let pipeline = if matches!(stage, crate::effects::PanelEffect::Wave(_)) {
                    let pipeline = &self.wave.as_ref().unwrap().1;
                    pipeline.bind_source(cmd, input.set);
                    pipeline
                } else if matches!(stage, crate::effects::PanelEffect::Refraction(..)) {
                    let pipeline = self.glass.as_ref().unwrap();
                    pipeline.bind_source(cmd, input.set);
                    pipeline
                } else {
                    self.effect
                        .bind_sources(cmd, &[input.set, self.overlays.descriptor(stage, input)]);
                    &self.effect
                };
                pipeline.draw(
                    cmd,
                    self.extent(),
                    panel_clip,
                    buffer,
                    stage_offset as u64,
                    1,
                );
            });
        }
    }
}

fn base_passes(panel: &PanelBlur) -> usize {
    panel.pyramid().map_or(2, |(levels, _)| 2 * levels)
}

fn stage_bytes(stage: &crate::effects::PanelEffect) -> usize {
    match stage {
        crate::effects::PanelEffect::Refraction(..) => 128,
        crate::effects::PanelEffect::Wave(_) => 64,
        crate::effects::PanelEffect::Kawase(p) => (2 * p.levels).max(1) * TEXTURE_STRIDE,
        _ => TEXTURE_STRIDE,
    }
}

pub(super) fn bytes(panel: &PanelBlur) -> usize {
    base_passes(panel) * TEXTURE_STRIDE + panel.effects.iter().map(stage_bytes).sum::<usize>()
}

fn pack(record: &mut [u8], output: vk::Extent2D, panel: &PanelBlur, rows: Option<i32>) {
    let step = panel.radius / 12.;
    let vertical = rows.is_some();
    let h = rows.unwrap_or(output.height as i32) as f32;
    let (bottom, radii, axis) = if vertical {
        (
            2. * h / output.height as f32 - 1.,
            if panel.effects.is_empty() {
                panel.filter_radii()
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
