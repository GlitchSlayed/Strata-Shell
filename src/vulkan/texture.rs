//! One reusable, tightly packed BGRA source for the diagnostic scene.
//! The worker keeps the descriptor immutable until all draws have retired.
use super::{Error, PhysicalDevice, vk};
use gpu_allocator::{
    MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator},
};
use smithay::reexports::ash::Device;

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

pub(super) struct Source {
    device: Device,
    allocator: Allocator,
    memory: Option<Allocation>,
    image: vk::Image,
    extent: vk::Extent3D,
    view: vk::ImageView,
    sampler: vk::Sampler,
    pool: vk::DescriptorPool,
    pub layout: vk::DescriptorSetLayout,
    pub set: vk::DescriptorSet,
}

impl Drop for Source {
    fn drop(&mut self) {
        // Null handles are allowed on partial construction. The pool owns its set.
        unsafe {
            self.device.destroy_descriptor_pool(self.pool, None);
            self.device.destroy_descriptor_set_layout(self.layout, None);
            self.device.destroy_sampler(self.sampler, None);
            self.device.destroy_image_view(self.view, None);
            self.device.destroy_image(self.image, None);
        }
        if let Some(memory) = self.memory.take()
            && let Err(error) = self.allocator.free(memory)
        {
            eprintln!("Vulkan source cleanup failed: {error}");
        }
    }
}

impl Source {
    pub fn new(gpu: &PhysicalDevice, device: &Device, size: vk::Extent2D) -> Result<Self, Error> {
        let allocator = super::allocator(gpu, device)?;
        let mut source = Self {
            device: device.clone(),
            allocator,
            memory: None,
            extent: vk::Extent3D {
                width: size.width,
                height: size.height,
                depth: 1,
            },
            image: vk::Image::null(),
            view: vk::ImageView::null(),
            sampler: vk::Sampler::null(),
            pool: vk::DescriptorPool::null(),
            layout: vk::DescriptorSetLayout::null(),
            set: vk::DescriptorSet::null(),
        };
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(FORMAT)
            .extent(source.extent)
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED);
        // These objects share one device and outlive every submission referencing them.
        unsafe {
            source.image = device.create_image(&info, None)?;
            let memory =
                source
                    .memory
                    .insert(source.allocator.allocate(&AllocationCreateDesc {
                        name: "sampled BGRA",
                        requirements: device.get_image_memory_requirements(source.image),
                        location: MemoryLocation::GpuOnly,
                        linear: false,
                        allocation_scheme: AllocationScheme::DedicatedImage(source.image),
                    })?);
            device.bind_image_memory(source.image, memory.memory(), memory.offset())?;
            source.view = device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(source.image)
                    .format(FORMAT)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .subresource_range(COLOR),
                None,
            )?;
            source.sampler = device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .min_filter(vk::Filter::NEAREST)
                    .mag_filter(vk::Filter::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            let kinds = [
                vk::DescriptorType::SAMPLED_IMAGE,
                vk::DescriptorType::SAMPLER,
            ];
            let bindings = [0, 1].map(|i| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(i as u32)
                    .descriptor_type(kinds[i])
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            });
            source.layout = device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let sizes =
                kinds.map(|ty| vk::DescriptorPoolSize::default().ty(ty).descriptor_count(1));
            source.pool = device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&sizes),
                None,
            )?;
            source.set = device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(source.pool)
                    .set_layouts(&[source.layout]),
            )?[0];
            let image = [vk::DescriptorImageInfo::default()
                .sampler(source.sampler)
                .image_view(source.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let writes = [0, 1].map(|i| {
                vk::WriteDescriptorSet::default()
                    .dst_set(source.set)
                    .dst_binding(i as u32)
                    .descriptor_type(kinds[i])
                    .image_info(&image)
            });
            device.update_descriptor_sets(&writes, &[]);
        }
        Ok(source)
    }

    pub fn upload(&self, cmd: vk::CommandBuffer, staging: vk::Buffer) {
        use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
        let image = vk::ImageMemoryBarrier2::default()
            .image(self.image)
            .subresource_range(COLOR)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        // A complete overwrite can discard the layout, but must still wait for prior
        // reads on this queue, even when the next frame uses another staging slot.
        let upload = image
            .old_layout(Layout::UNDEFINED)
            .src_stage_mask(Stage::FRAGMENT_SHADER)
            .new_layout(Layout::TRANSFER_DST_OPTIMAL)
            .dst_stage_mask(Stage::COPY)
            .dst_access_mask(Access::TRANSFER_WRITE);
        let sample = image
            .old_layout(Layout::TRANSFER_DST_OPTIMAL)
            .src_stage_mask(Stage::COPY)
            .src_access_mask(Access::TRANSFER_WRITE)
            .new_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
            .dst_stage_mask(Stage::FRAGMENT_SHADER)
            .dst_access_mask(Access::SHADER_SAMPLED_READ);
        let region = vk::BufferImageCopy::default()
            .image_extent(self.extent)
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1),
            );
        unsafe {
            self.device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[upload]),
            );
            self.device.cmd_copy_buffer_to_image(
                cmd,
                staging,
                self.image,
                Layout::TRANSFER_DST_OPTIMAL,
                &[region],
            );
            self.device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&[sample]),
            );
        }
    }
}
