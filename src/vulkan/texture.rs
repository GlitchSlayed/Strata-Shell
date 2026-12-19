//! Sample staged BGRA images or explicit-modifier DMA-BUFs in their import format.
//! The worker keeps the descriptor immutable until all draws have retired.
use super::{
    Error, PhysicalDevice,
    dmabuf::{ImageUse, Imported},
    vk,
};
use gpu_allocator::{
    MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator},
};
use smithay::{
    backend::allocator::{Buffer, dmabuf::Dmabuf, format::has_alpha},
    reexports::ash::Device,
};

type RasterRect = smithay::utils::Rectangle<i32, smithay::utils::Buffer>;

const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

struct Uploaded {
    device: Device,
    allocator: Allocator,
    memory: Option<Allocation>,
    format: vk::Format,
    image: vk::Image,
    extent: vk::Extent3D,
}

impl Drop for Uploaded {
    fn drop(&mut self) {
        unsafe { self.device.destroy_image(self.image, None) };
        if let Some(memory) = self.memory.take()
            && let Err(error) = self.allocator.free(memory)
        {
            eprintln!("Vulkan source cleanup failed: {error}");
        }
    }
}

enum Backing {
    Staged(Box<Uploaded>),
    Imported { image: Imported, family: u32 },
}

pub(super) struct Source {
    pub extent: vk::Extent2D,
    device: Device,
    backing: Backing,
    view: vk::ImageView,
    sampler: vk::Sampler,
    linear: bool,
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
        }
        // The backing owns the image and outlives its view.
    }
}

fn supports_linear(gpu: &PhysicalDevice, backing: &Backing) -> bool {
    let features = match backing {
        Backing::Staged(upload) => {
            let mut props = vk::FormatProperties2::default();
            // SAFETY: same physical device, core format, no pNext chain.
            unsafe { gpu.get_format_properties(upload.format, &mut props) };
            props.format_properties.optimal_tiling_features
        }
        Backing::Imported { image, .. } => image.tiling_features,
    };
    features.contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR)
}

fn sampler(device: &Device, linear: bool) -> Result<vk::Sampler, Error> {
    let filter = if linear {
        vk::Filter::LINEAR
    } else {
        vk::Filter::NEAREST
    };
    Ok(unsafe {
        device.create_sampler(
            &vk::SamplerCreateInfo::default()
                .min_filter(filter)
                .mag_filter(filter)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
            None,
        )?
    })
}

impl Source {
    pub fn new(gpu: &PhysicalDevice, device: &Device, size: vk::Extent2D) -> Result<Self, Error> {
        Self::staged(gpu, device, size, FORMAT, vk::ImageUsageFlags::TRANSFER_DST)
    }

    pub fn rgba(gpu: &PhysicalDevice, device: &Device, size: vk::Extent2D) -> Result<Self, Error> {
        Self::staged(gpu, device, size, vk::Format::R8G8B8A8_UNORM, vk::ImageUsageFlags::TRANSFER_DST)
    }

    pub fn attachment(gpu: &PhysicalDevice, device: &Device, size: vk::Extent2D, format: vk::Format) -> Result<Self, Error> {
        let mut image = Self::staged(gpu, device, size, format, vk::ImageUsageFlags::COLOR_ATTACHMENT)?;
        if !image.select_filter(gpu, true)? {
            return Err("panel attachment lacks linear filtering".into());
        }
        Ok(image)
    }

    pub fn attachment_handles(&self) -> (vk::Image, vk::ImageView) {
        let Backing::Staged(upload) = &self.backing else { unreachable!() };
        (upload.image, self.view)
    }

    fn staged(
        gpu: &PhysicalDevice,
        device: &Device,
        size: vk::Extent2D,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, Error> {
        let allocator = super::allocator(gpu, device)?;
        let mut source = Box::new(Uploaded {
            device: device.clone(),
            allocator,
            memory: None,
            format,
            extent: vk::Extent3D {
                width: size.width,
                height: size.height,
                depth: 1,
            },
            image: vk::Image::null(),
        });
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(source.extent)
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(usage | vk::ImageUsageFlags::SAMPLED);
        // These objects share one device and outlive every submission referencing them.
        unsafe {
            source.image = device.create_image(&info, None)?;
            let memory =
                source
                    .memory
                    .insert(source.allocator.allocate(&AllocationCreateDesc {
                        name: "sampled shell or client image",
                        requirements: device.get_image_memory_requirements(source.image),
                        location: MemoryLocation::GpuOnly,
                        linear: false,
                        allocation_scheme: AllocationScheme::DedicatedImage(source.image),
                    })?);
            device.bind_image_memory(source.image, memory.memory(), memory.offset())?;
        }
        Self::with_backing(device, Backing::Staged(source), false, size, false)
    }

    pub fn from_dmabuf(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        buffer: Dmabuf,
        expected: vk::Extent2D,
    ) -> Result<Self, Error> {
        Self::from_client(gpu, device, family, buffer, expected, false)
    }

    pub fn from_client(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        buffer: Dmabuf,
        expected: vk::Extent2D,
        linear: bool,
    ) -> Result<Self, Error> {
        if buffer.width() != expected.width || buffer.height() != expected.height {
            return Err("unexpected DMA-BUF sampling extent".into());
        }
        let opaque = !has_alpha(buffer.format().code);
        let image = Imported::new(gpu, device, buffer, vk::ImageUsageFlags::SAMPLED)?;
        let backing = Backing::Imported { image, family };
        if linear && !supports_linear(gpu, &backing) {
            return Err("DMA-BUF modifier lacks linear filtering".into());
        }
        Self::with_backing(device, backing, opaque, expected, linear)
    }

    fn with_backing(
        device: &Device,
        backing: Backing,
        opaque: bool,
        extent: vk::Extent2D,
        linear: bool,
    ) -> Result<Self, Error> {
        let (image, format) = match &backing {
            Backing::Staged(upload) => (upload.image, upload.format),
            Backing::Imported { image, .. } => (image.image, image.format),
        };
        let mut source = Self {
            extent,
            device: device.clone(),
            backing,
            view: vk::ImageView::null(),
            sampler: vk::Sampler::null(),
            linear,
            pool: vk::DescriptorPool::null(),
            layout: vk::DescriptorSetLayout::null(),
            set: vk::DescriptorSet::null(),
        };
        let mut components = vk::ComponentMapping::default();
        if opaque {
            // XRGB/XBGR padding is not alpha. Never let it punch holes in the scene.
            components.a = vk::ComponentSwizzle::ONE;
        }
        unsafe {
            source.view = device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .components(components)
                    .format(format)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .subresource_range(COLOR),
                None,
            )?;
            source.sampler = sampler(device, linear)?;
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

    /// Called only after the previous slot fence has retired reads of this
    /// descriptor. Changing a viewport must not reupload unchanged SHM texels.
    pub fn select_filter(&mut self, gpu: &PhysicalDevice, linear: bool) -> Result<bool, Error> {
        if linear == self.linear {
            return Ok(true);
        }
        if linear && !supports_linear(gpu, &self.backing) {
            return Ok(false);
        }
        let next = sampler(&self.device, linear)?;
        let image = [vk::DescriptorImageInfo::default().sampler(next)];
        let update = vk::WriteDescriptorSet::default()
            .dst_set(self.set)
            .dst_binding(1)
            .descriptor_type(vk::DescriptorType::SAMPLER)
            .image_info(&image);
        unsafe {
            self.device.update_descriptor_sets(&[update], &[]);
            self.device.destroy_sampler(self.sampler, None);
        }
        self.sampler = next;
        self.linear = linear;
        Ok(true)
    }

    pub fn prepare(&self, cmd: vk::CommandBuffer, staging: vk::Buffer) {
        self.prepare_at(cmd, staging, 0, None);
    }

    pub fn prepare_at(
        &self,
        cmd: vk::CommandBuffer,
        staging: vk::Buffer,
        offset: u64,
        region: Option<RasterRect>,
    ) {
        match &self.backing {
            Backing::Staged(upload) => upload.record(cmd, staging, offset, region),
            Backing::Imported { image, family } => {
                let [acquire, _] = image.ownership(*family, ImageUse::Sampled);
                unsafe {
                    self.device.cmd_pipeline_barrier2(
                        cmd,
                        &vk::DependencyInfo::default().image_memory_barriers(&[acquire]),
                    )
                };
            }
        }
    }

    pub fn release(&self, cmd: vk::CommandBuffer) {
        if let Backing::Imported { image, family } = &self.backing {
            let [_, release] = image.ownership(*family, ImageUse::Sampled);
            unsafe {
                self.device.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&[release]),
                )
            };
        }
    }
}

impl Uploaded {
    fn record(
        &self,
        cmd: vk::CommandBuffer,
        staging: vk::Buffer,
        offset: u64,
        region: Option<RasterRect>,
    ) {
        use vk::{AccessFlags2 as Access, ImageLayout as Layout, PipelineStageFlags2 as Stage};
        let image = vk::ImageMemoryBarrier2::default()
            .image(self.image)
            .subresource_range(COLOR)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        let (origin, extent) = if let Some(rect) = region {
            (
                vk::Offset3D {
                    x: rect.loc.x,
                    y: rect.loc.y,
                    z: 0,
                },
                vk::Extent3D {
                    width: rect.size.w as u32,
                    height: rect.size.h as u32,
                    depth: 1,
                },
            )
        } else {
            (vk::Offset3D::default(), self.extent)
        };
        // Only a complete overwrite may discard the previous layout. A
        // partial transfer needs all unmodified texels from the retired image.
        let upload = image
            .old_layout(if extent == self.extent {
                Layout::UNDEFINED
            } else {
                Layout::SHADER_READ_ONLY_OPTIMAL
            })
            .src_stage_mask(Stage::FRAGMENT_SHADER | Stage::COPY)
            .src_access_mask(Access::SHADER_SAMPLED_READ | Access::TRANSFER_WRITE)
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
            .buffer_offset(offset)
            .image_offset(origin)
            .image_extent(extent)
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
