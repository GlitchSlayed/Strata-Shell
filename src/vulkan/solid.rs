//! Ordered instanced solid rectangles with premultiplied source-over blending.
use super::{Error, vk};
use scopeguard::{ScopeGuard, guard};
use smithay::reexports::ash::{Device, util::read_spv};

pub(super) struct Solids {
    device: Device,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

impl Drop for Solids {
    fn drop(&mut self) {
        unsafe {
            self.device.destroy_pipeline(self.pipeline, None);
            self.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

pub(super) struct Quad {
    pub bounds: vk::Rect2D,
    pub rgba: [f32; 4],
}

pub(super) const STRIDE: usize = 32;

pub(super) fn pack(dst: &mut [u8], extent: vk::Extent2D, quads: &[Quad]) {
    assert_eq!(dst.len(), quads.len() * STRIDE);
    let x = |v: f32| v * 2. / extent.width as f32 - 1.;
    let y = |v: f32| v * 2. / extent.height as f32 - 1.;
    for (bytes, quad) in dst.chunks_exact_mut(STRIDE).zip(quads) {
        let left = quad.bounds.offset.x as f32;
        let top = quad.bounds.offset.y as f32;
        let corners = [
            x(left),
            y(top),
            x(left + quad.bounds.extent.width as f32),
            y(top + quad.bounds.extent.height as f32),
        ];
        for (dst, value) in bytes
            .chunks_exact_mut(4)
            .zip(corners.into_iter().chain(quad.rgba))
        {
            dst.copy_from_slice(&value.to_ne_bytes());
        }
    }
}

impl Solids {
    pub fn new(device: &Device, format: vk::Format) -> Result<Self, Error> {
        let code = read_spv(&mut std::io::Cursor::new(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/solid.spv"
        ))))?;
        unsafe {
            let shader = guard(
                device.create_shader_module(
                    &vk::ShaderModuleCreateInfo::default().code(&code),
                    None,
                )?,
                |m| device.destroy_shader_module(m, None),
            );
            let layout = guard(
                device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default(), None)?,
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
                .stride(STRIDE as u32)
                .input_rate(vk::VertexInputRate::INSTANCE)];
            let attributes = [0, 1].map(|location| {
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
            let attachments = [vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(vk::BlendFactor::ONE)
                .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                .src_alpha_blend_factor(vk::BlendFactor::ONE)
                .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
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
