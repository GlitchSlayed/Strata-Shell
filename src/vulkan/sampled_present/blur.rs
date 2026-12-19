use super::{
    Blend, COLOR, Client, Device, Error, PhysicalDevice, Pipeline, Source, TEXTURE_STRIDE, vk,
};
use crate::client_scene::PanelBlur;

pub(in crate::vulkan) struct Band {
    pub(in crate::vulkan) valid: bool,
    // The vertical pass overwrites the raw scene after its last read.
    raw: Source,
    horizontal: Source,
    texture: Pipeline,
    solid: Pipeline,
    filter: Pipeline,
}

impl Band {
    pub(in crate::vulkan) fn extent(&self) -> vk::Extent2D {
        self.raw.extent
    }

    pub(in crate::vulkan) fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        size: vk::Extent2D,
    ) -> Result<Self, Error> {
        let format = vk::Format::R8G8B8A8_UNORM;
        let raw = Source::attachment(gpu, device, size, format)?;
        Ok(Self {
            valid: false,
            texture: Pipeline::sampled(device, format, raw.layout, Blend::Over)?,
            solid: Pipeline::solid(device, format)?,
            filter: Pipeline::gaussian(device, format, raw.layout, Blend::Replace)?,
            horizontal: Source::attachment(gpu, device, size, format)?,
            raw,
        })
    }

    pub(super) fn result(&self) -> vk::DescriptorSet {
        self.raw.set
    }

    pub(super) fn sample(&self, panel: PanelBlur) -> super::Sample {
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

    pub(super) fn pack(&self, records: &mut [u8], panel: PanelBlur) {
        let (horizontal, vertical) = records.split_at_mut(TEXTURE_STRIDE);
        pack(horizontal, self.extent(), panel, false);
        pack(vertical, self.extent(), panel, true);
    }

    pub(super) fn record(
        &self,
        device: &Device,
        cmd: vk::CommandBuffer,
        output: vk::Extent2D,
        buffer: vk::Buffer,
        offset: usize,
        desktop: &[Client<'_>],
    ) {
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
        render(device, cmd, &self.horizontal, || {
            self.filter.bind_source(cmd, self.raw.set);
            self.filter.draw(
                cmd,
                self.extent(),
                clip,
                buffer,
                (offset - 2 * TEXTURE_STRIDE) as u64,
                1,
            );
        });
        render(device, cmd, &self.raw, || {
            self.filter.bind_source(cmd, self.horizontal.set);
            self.filter.draw(
                cmd,
                self.extent(),
                clip,
                buffer,
                (offset - TEXTURE_STRIDE) as u64,
                1,
            );
        });
    }
}

fn pack(record: &mut [u8], output: vk::Extent2D, panel: PanelBlur, vertical: bool) {
    let step = panel.radius / 12.;
    let h = panel.height as f32;
    let (bottom, radii, axis) = if vertical {
        (
            2. * h / output.height as f32 - 1.,
            panel.radii,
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
