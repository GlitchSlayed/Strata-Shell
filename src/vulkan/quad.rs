//! Instanced solid and sampled rectangles with replacement, source-over and multiplicative blending.
use super::{Error, vk};
use scopeguard::{ScopeGuard, guard};
use smithay::reexports::ash::{Device, util::read_spv};

pub(super) struct Pipeline {
    device: Device,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_pipeline(self.pipeline, None);
            self.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

pub(super) const SOLID_STRIDE: usize = 2 * 16;
pub(super) const ROUNDED_STRIDE: usize = 4 * 16;
pub(super) const TEXTURE_STRIDE: usize = 3 * 16;

pub(super) struct Solid {
    pub bounds: vk::Rect2D,
    pub rgba: [f32; 4],
}

/// Normalized UV edges: the origin is the top-left of the destination, and
/// each delta spans the *entire* unclipped width or height of that rectangle.
#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub bounds: vk::Rect2D,
    pub origin: [f32; 2],
    pub dx: [f32; 2],
    pub dy: [f32; 2],
    pub opacity: f32,
}

fn corners(bounds: vk::Rect2D, extent: vk::Extent2D) -> [f32; 4] {
    let x = |v: f32| v * 2. / extent.width as f32 - 1.;
    let y = |v: f32| v * 2. / extent.height as f32 - 1.;
    let left = bounds.offset.x as f32;
    let top = bounds.offset.y as f32;
    [
        x(left),
        y(top),
        x(left + bounds.extent.width as f32),
        y(top + bounds.extent.height as f32),
    ]
}

pub(super) fn pack<const N: usize>(dst: &mut [u8], vectors: [[f32; 4]; N]) {
    assert_eq!(dst.len(), N * 16);
    for (dst, value) in dst.chunks_exact_mut(4).zip(vectors.into_iter().flatten()) {
        dst.copy_from_slice(&value.to_ne_bytes());
    }
}

pub(super) fn pack_crop(
    dst: &mut [u8],
    extent: vk::Extent2D,
    (x, y, w, h): (i32, i32, i32, i32),
    radii: [f32; 2],
) {
    let bounds = vk::Rect2D {
        offset: vk::Offset2D { x, y },
        extent: vk::Extent2D { width: w.max(0) as u32, height: h.max(0) as u32 },
    };
    pack(dst, [
        corners(bounds, extent),
        [x as f32, y as f32, w as f32, h as f32],
        [radii[0], radii[1], 0., 0.],
    ]);
}

pub(super) fn pack_gradient(
    dst: &mut [u8],
    extent: vk::Extent2D,
    panel: crate::client_scene::PanelGradient,
) {
    let h = panel.height as f32;
    let bottom = if panel.bottom { 1. } else { 0. };
    pack(dst, [
        [1., 2. * h / extent.height as f32 - 1., bottom, 0.],
        [extent.width as f32, h, panel.radii[0], panel.radii[1]],
        panel.color.map(|c| f32::from(c) / 255.),
    ]);
}

impl Solid {
    pub fn pack(&self, dst: &mut [u8], extent: vk::Extent2D) {
        pack(dst, [corners(self.bounds, extent), self.rgba]);
    }
}

/// Resolve shared edges before deriving half extents. The Vulkan conversion
/// takes straight-alpha shell inks; the blend pipeline consumes premultiplied RGBA.
pub(super) fn pack_rounded(
    item: crate::shell_ui::rounded::Rounded,
    scale: f64,
    dst: &mut [u8],
    extent: vk::Extent2D,
) {
    let (x, y, w, h) = crate::output_scale::rect(item.bounds, scale);
    let bounds = vk::Rect2D {
        offset: vk::Offset2D { x, y },
        extent: vk::Extent2D {
            width: w.max(0) as u32,
            height: h.max(0) as u32,
        },
    };
    let half_w = bounds.extent.width as f32 * 0.5;
    let half_h = bounds.extent.height as f32 * 0.5;
    let radius = (item.radius * scale as f32).clamp(0., half_w.min(half_h));
    let (border, width) = item.stroke.unwrap_or(([0; 4], 0.));
    let ink = |[r, g, b, a]: [u8; 4]| {
        let alpha = f32::from(a) / 255.;
        [r, g, b, 255].map(|c| f32::from(c) * alpha / 255.)
    };
    pack(
        dst,
        [
            corners(bounds, extent),
            [half_w, half_h, radius, width.max(0.) * scale as f32],
            ink(item.fill),
            ink(border),
        ],
    );
}

impl Sample {
    pub fn pack(&self, dst: &mut [u8], extent: vk::Extent2D) {
        pack(
            dst,
            [
                corners(self.bounds, extent),
                [self.origin[0], self.origin[1], self.dx[0], self.dx[1]],
                [self.dy[0], self.dy[1], self.opacity, 0.],
            ],
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Blend {
    Over,
    Replace,
    Multiply,
}

impl Pipeline {
    pub fn solid(device: &Device, format: vk::Format) -> Result<Self, Error> {
        Self::solid_blend(device, format, Blend::Over)
    }

    pub fn solid_blend(device: &Device, format: vk::Format, blend: Blend) -> Result<Self, Error> {
        Self::new(
            device,
            format,
            include_bytes!(concat!(env!("OUT_DIR"), "/solid.spv")),
            &[],
            [0, 1],
            blend,
        )
    }

    pub fn backdrop_crop(device: &Device, format: vk::Format, layout: vk::DescriptorSetLayout) -> Result<Self, Error> {
        Self::new(device, format, include_bytes!(concat!(env!("OUT_DIR"), "/backdrop_crop.spv")),
            &[layout], [0, 1, 2], Blend::Over)
    }

    pub fn panel_effect(device: &Device, format: vk::Format, layout: vk::DescriptorSetLayout) -> Result<Self, Error> {
        Self::new(device, format, include_bytes!(concat!(env!("OUT_DIR"), "/panel_effect.spv")), &[layout, layout], [0, 1, 2], Blend::Replace)
    }

    pub fn refraction(device: &Device, format: vk::Format, layout: vk::DescriptorSetLayout) -> Result<Self, Error> {
        Self::new(device, format, include_bytes!(concat!(env!("OUT_DIR"), "/refraction.spv")),
            &[layout], [0, 1, 2, 3, 4, 5, 6, 7], Blend::Replace)
    }

    pub fn wave(device: &Device, format: vk::Format, layout: vk::DescriptorSetLayout) -> Result<Self, Error> {
        Self::new(device, format, include_bytes!(concat!(env!("OUT_DIR"), "/wave.spv")),
            &[layout], [0, 1, 2, 3], Blend::Replace)
    }

    pub fn kawase(device: &Device, format: vk::Format, layout: vk::DescriptorSetLayout) -> Result<Self, Error> {
        Self::new(device, format, include_bytes!(concat!(env!("OUT_DIR"), "/kawase.spv")),
            &[layout, layout], [0, 1, 2], Blend::Replace)
    }

    pub fn gaussian(device: &Device, format: vk::Format, layout: vk::DescriptorSetLayout, blend: Blend) -> Result<Self, Error> {
        Self::new(device, format, include_bytes!(concat!(env!("OUT_DIR"), "/gaussian.spv")), &[layout], [0, 1, 2], blend)
    }

    pub fn panel_gradient(device: &Device, format: vk::Format) -> Result<Self, Error> {
        Self::new(
            device,
            format,
            include_bytes!(concat!(env!("OUT_DIR"), "/panel_gradient.spv")),
            &[],
            [0, 1, 2],
            Blend::Over,
        )
    }

    pub fn rounded(device: &Device, format: vk::Format) -> Result<Self, Error> {
        Self::new(
            device,
            format,
            include_bytes!(concat!(env!("OUT_DIR"), "/rounded.spv")),
            &[],
            [0, 1, 2, 3],
            Blend::Over,
        )
    }

    pub fn sampled(
        device: &Device,
        format: vk::Format,
        layout: vk::DescriptorSetLayout,
        blend: Blend,
    ) -> Result<Self, Error> {
        Self::new(
            device,
            format,
            include_bytes!(concat!(env!("OUT_DIR"), "/texture.spv")),
            &[layout],
            [0, 1, 2],
            blend,
        )
    }

    fn new<const N: usize>(
        device: &Device,
        format: vk::Format,
        bytes: &[u8],
        sets: &[vk::DescriptorSetLayout],
        locations: [u32; N],
        blend: Blend,
    ) -> Result<Self, Error> {
        let code = read_spv(&mut std::io::Cursor::new(bytes))?;
        unsafe {
            let shader = guard(
                device.create_shader_module(
                    &vk::ShaderModuleCreateInfo::default().code(&code),
                    None,
                )?,
                |m| device.destroy_shader_module(m, None),
            );
            let layout = guard(
                device.create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default().set_layouts(sets),
                    None,
                )?,
                |l| device.destroy_pipeline_layout(l, None),
            );
            let stage = vk::PipelineShaderStageCreateInfo::default().module(*shader);
            let stages = [
                stage.stage(vk::ShaderStageFlags::VERTEX).name(c"vertex"),
                stage
                    .stage(vk::ShaderStageFlags::FRAGMENT)
                    .name(c"fragment"),
            ];
            let bindings = [vk::VertexInputBindingDescription::default()
                .stride((N * 16) as u32)
                .input_rate(vk::VertexInputRate::INSTANCE)];
            let attributes = locations.map(|location| {
                vk::VertexInputAttributeDescription::default()
                    .location(location)
                    .format(vk::Format::R32G32B32A32_SFLOAT)
                    .offset(location * 16)
            });
            let vertex = vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings)
                .vertex_attribute_descriptions(&attributes);
            let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
                .topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
            let viewport = vk::PipelineViewportStateCreateInfo::default()
                .viewport_count(1)
                .scissor_count(1);
            let dynamic = vk::PipelineDynamicStateCreateInfo::default()
                .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
            let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.);
            let samples = vk::PipelineMultisampleStateCreateInfo::default()
                .rasterization_samples(vk::SampleCountFlags::TYPE_1);
            let (src, dst) = match blend {
                Blend::Multiply => (vk::BlendFactor::ZERO, vk::BlendFactor::SRC_COLOR),
                _ => (vk::BlendFactor::ONE, vk::BlendFactor::ONE_MINUS_SRC_ALPHA),
            };
            let attachments = [vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(blend != Blend::Replace)
                .src_color_blend_factor(src)
                .dst_color_blend_factor(dst)
                .src_alpha_blend_factor(src)
                .dst_alpha_blend_factor(dst)
                .color_write_mask(vk::ColorComponentFlags::RGBA)];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&attachments);
            let formats = [format];
            let mut target =
                vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
            let info = vk::GraphicsPipelineCreateInfo::default()
                .push_next(&mut target)
                .layout(*layout)
                .stages(&stages)
                .vertex_input_state(&vertex)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .dynamic_state(&dynamic)
                .rasterization_state(&raster)
                .multisample_state(&samples)
                .color_blend_state(&blend);
            let pipeline = device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
                .map_err(|(partial, error)| {
                    for pipeline in partial {
                        device.destroy_pipeline(pipeline, None);
                    }
                    error
                })?[0];
            Ok(Self {
                device: device.clone(),
                pipeline,
                layout: ScopeGuard::into_inner(layout),
            })
        }
    }

    pub fn bind_source(&self, cmd: vk::CommandBuffer, source: vk::DescriptorSet) {
        self.bind_sources(cmd, &[source]);
    }

    pub fn bind_sources(&self, cmd: vk::CommandBuffer, sources: &[vk::DescriptorSet]) {
        unsafe {
            self.device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.layout,
                0,
                sources,
                &[],
            );
        }
    }

    pub fn draw(
        &self,
        cmd: vk::CommandBuffer,
        extent: vk::Extent2D,
        clip: vk::Rect2D,
        buffer: vk::Buffer,
        offset: u64,
        count: u32,
    ) {
        let viewport = vk::Viewport::default()
            .width(extent.width as f32)
            .height(extent.height as f32)
            .max_depth(1.);
        unsafe {
            self.device
                .cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            self.device.cmd_set_viewport(cmd, 0, &[viewport]);
            self.device.cmd_set_scissor(cmd, 0, &[clip]);
            self.device
                .cmd_bind_vertex_buffers(cmd, 0, &[buffer], &[offset]);
            self.device.cmd_draw(cmd, 4, count, 0, 0);
        }
    }
}
