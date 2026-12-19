//! Reusable graphics submissions. Swapchain images have independent presentation lifetimes.
use super::{Error, PhysicalDevice, khr, vk};
use gpu_allocator::{
    MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator},
};
use scopeguard::{ScopeGuard, guard};
use smithay::reexports::ash::Device;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};

pub(super) struct Frames {
    device: Device,
    allocator: Allocator,
    slots: Vec<Slot>,
    next: usize,
}

pub(super) struct Slot {
    pool: vk::CommandPool,
    pub cmd: vk::CommandBuffer,
    pub acquired: vk::Semaphore,
    producers: Vec<vk::Semaphore>,
    release: Option<vk::Semaphore>,
    pub staging: vk::Buffer,
    memory: Allocation,
    fence: vk::Fence,
    pending: bool,
    capacity: usize,
}

impl Frames {
    pub fn new(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        capacity: usize,
    ) -> Result<Self, Error> {
        Self::with_staging(gpu, device, family, capacity, MemoryLocation::CpuToGpu, 2)
    }

    /// A CPU pixel walk over write-combined upload memory can stall the
    /// presentation loop. Readback slots prefer host-cached allocations.
    pub fn for_readback(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        capacity: usize,
    ) -> Result<Self, Error> {
        Self::with_staging(gpu, device, family, capacity, MemoryLocation::GpuToCpu, 2)
    }

    pub fn single_upload(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        capacity: usize,
    ) -> Result<Self, Error> {
        Self::with_staging(gpu, device, family, capacity, MemoryLocation::CpuToGpu, 1)
    }

    fn with_staging(
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        capacity: usize,
        location: MemoryLocation,
        count: usize,
    ) -> Result<Self, Error> {
        let allocator = super::allocator(gpu, device)?;
        let mut frames = Self {
            device: device.clone(),
            allocator,
            slots: Vec::with_capacity(count),
            next: 0,
        };
        for _ in 0..count {
            frames.slots.push(Slot::new(
                device,
                &mut frames.allocator,
                family,
                capacity,
                location,
            )?);
        }
        Ok(frames)
    }

    pub fn retire(&mut self) -> Result<(), Error> {
        for slot in &mut self.slots {
            slot.wait(&self.device)?;
        }
        Ok(())
    }

    fn next_index(&mut self) -> Result<usize, Error> {
        let index = self.next;
        self.slots[index].wait(&self.device)?;
        self.next = (index + 1) % self.slots.len();
        Ok(index)
    }

    /// Borrow only staging memory for a synchronous submission on another slot.
    pub fn staging(&mut self) -> Result<&mut Slot, Error> {
        let index = self.next_index()?;
        Ok(&mut self.slots[index])
    }

    pub fn begin(&mut self) -> Result<&mut Slot, Error> {
        let index = self.next_index()?;
        let slot = &mut self.slots[index];
        // Only this worker records into this pool, after all its commands have retired.
        unsafe {
            self.device
                .reset_command_pool(slot.pool, vk::CommandPoolResetFlags::empty())?;
            self.device.begin_command_buffer(
                slot.cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
        }
        Ok(slot)
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        for mut slot in self.slots.drain(..) {
            unsafe {
                if slot.wait(&self.device).is_err() {
                    let _ = self.device.device_wait_idle();
                }
                self.device.destroy_command_pool(slot.pool, None);
                self.device.destroy_semaphore(slot.acquired, None);
                for semaphore in slot.producers.drain(..) {
                    self.device.destroy_semaphore(semaphore, None);
                }
                if let Some(release) = slot.release {
                    self.device.destroy_semaphore(release, None);
                }
                self.device.destroy_fence(slot.fence, None);
                self.device.destroy_buffer(slot.staging, None);
            }
            if let Err(error) = self.allocator.free(slot.memory) {
                eprintln!("Vulkan staging cleanup failed: {error}");
            }
        }
    }
}

impl Slot {
    fn new(
        device: &Device,
        allocator: &mut Allocator,
        family: u32,
        capacity: usize,
        location: MemoryLocation,
    ) -> Result<Self, Error> {
        // Guards unwind partially constructed slots before the allocator or device is released.
        unsafe {
            let pool = guard(
                device.create_command_pool(
                    &vk::CommandPoolCreateInfo::default().queue_family_index(family),
                    None,
                )?,
                |pool| device.destroy_command_pool(pool, None),
            );
            let cmd = device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(*pool)
                    .command_buffer_count(1),
            )?[0];
            let acquired = guard(
                device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?,
                |sem| device.destroy_semaphore(sem, None),
            );
            let fence = guard(
                device.create_fence(&vk::FenceCreateInfo::default(), None)?,
                |fence| device.destroy_fence(fence, None),
            );
            let staging = guard(
                device.create_buffer(
                    &vk::BufferCreateInfo::default().size(capacity as u64).usage(
                        vk::BufferUsageFlags::TRANSFER_SRC
                            | vk::BufferUsageFlags::TRANSFER_DST
                            | vk::BufferUsageFlags::VERTEX_BUFFER,
                    ),
                    None,
                )?,
                |buffer| device.destroy_buffer(buffer, None),
            );
            let memory = allocator.allocate(&AllocationCreateDesc {
                name: if location == MemoryLocation::GpuToCpu {
                    "frame readback"
                } else {
                    "frame upload"
                },
                requirements: device.get_buffer_memory_requirements(*staging),
                location,
                linear: true,
                allocation_scheme: AllocationScheme::DedicatedBuffer(*staging),
            })?;
            if let Err(error) =
                device.bind_buffer_memory(*staging, memory.memory(), memory.offset())
            {
                drop(staging);
                allocator.free(memory)?;
                return Err(error.into());
            }
            Ok(Self {
                pool: ScopeGuard::into_inner(pool),
                cmd,
                acquired: ScopeGuard::into_inner(acquired),
                producers: Vec::new(),
                release: None,
                fence: ScopeGuard::into_inner(fence),
                staging: ScopeGuard::into_inner(staging),
                memory,
                pending: false,
                capacity,
            })
        }
    }

    pub fn readback(&mut self, device: &Device) -> Result<&[u8], Error> {
        self.wait(device)?;
        if !self
            .memory
            .memory_properties()
            .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
        {
            // Each slot owns its entire dedicated allocation.
            unsafe {
                device.invalidate_mapped_memory_ranges(&[vk::MappedMemoryRange::default()
                    .memory(self.memory.memory())
                    .size(vk::WHOLE_SIZE)])?;
            }
        }
        Ok(self.mapped()?)
    }

    pub fn mapped(&mut self) -> Result<&mut [u8], Error> {
        if self.pending {
            return Err("upload still in flight".into());
        }
        let bytes = self
            .memory
            .mapped_slice_mut()
            .ok_or("upload memory is unmapped")?;
        Ok(&mut bytes[..self.capacity])
    }

    /// Import one temporary wait per committed attachment. The fence for this
    /// slot retires them all before reuse. Keep WSI acquisition independent.
    pub fn producer_waits(
        &mut self,
        gpu: &PhysicalDevice,
        device: &Device,
        acquires: impl IntoIterator<Item = OwnedFd>,
    ) -> Result<Vec<vk::SemaphoreSubmitInfo<'static>>, Error> {
        let api = khr::external_semaphore_fd::Device::new(gpu.instance().handle(), device);
        let mut waits = Vec::new();
        for (i, fd) in acquires.into_iter().enumerate() {
            if i == self.producers.len() {
                self.producers.push(unsafe {
                    device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?
                });
            }
            let semaphore = self.producers[i];
            let import = vk::ImportSemaphoreFdInfoKHR::default()
                .semaphore(semaphore)
                .flags(vk::SemaphoreImportFlags::TEMPORARY)
                .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD)
                .fd(fd.as_raw_fd());
            unsafe { api.import_semaphore_fd(&import)? };
            // Vulkan takes ownership only if the import succeeds.
            let _ = fd.into_raw_fd();
            waits.push(
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(semaphore)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
            );
        }
        Ok(waits)
    }

    /// Exchange sync_file ownership around a submission that reads or writes
    /// shared images. Empty waits mean ready producers; a -1 export is signaled.
    pub fn submit_external(
        &mut self,
        gpu: &PhysicalDevice,
        device: &Device,
        family: u32,
        acquires: impl IntoIterator<Item = OwnedFd>,
    ) -> Result<Option<OwnedFd>, Error> {
        let api = khr::external_semaphore_fd::Device::new(gpu.instance().handle(), device);
        let handle = vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD;
        let release = match self.release {
            Some(semaphore) => semaphore,
            None => {
                let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(handle);
                let info = vk::SemaphoreCreateInfo::default().push_next(&mut export);
                let semaphore = unsafe { device.create_semaphore(&info, None)? };
                self.release = Some(semaphore);
                semaphore
            }
        };
        let waits = self.producer_waits(gpu, device, acquires)?;
        let signal = vk::SemaphoreSubmitInfo::default()
            .semaphore(release)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
        self.submit(
            device,
            unsafe { device.get_device_queue(family, 0) },
            &waits,
            &[signal],
        )?;
        // SYNC_FD transfers the payload. The next use of this slot waits for
        // completion before signaling the now-unsignaled semaphore again.
        let fd = unsafe {
            api.get_semaphore_fd(
                &vk::SemaphoreGetFdInfoKHR::default()
                    .semaphore(release)
                    .handle_type(handle),
            )?
        };
        match fd {
            -1 => Ok(None),
            0.. => Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) })),
            _ => Err("invalid sync_file export".into()),
        }
    }

    pub fn flush(&self, device: &Device) -> Result<(), Error> {
        unsafe {
            if !self
                .memory
                .memory_properties()
                .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
            {
                device.flush_mapped_memory_ranges(&[vk::MappedMemoryRange::default()
                    .memory(self.memory.memory())
                    .size(vk::WHOLE_SIZE)])?;
            }
        }
        Ok(())
    }

    pub fn submit(
        &mut self,
        device: &Device,
        queue: vk::Queue,
        wait: &[vk::SemaphoreSubmitInfo<'_>],
        signal: &[vk::SemaphoreSubmitInfo<'_>],
    ) -> Result<(), Error> {
        let commands = [vk::CommandBufferSubmitInfo::default().command_buffer(self.cmd)];
        let submit = vk::SubmitInfo2::default()
            .command_buffer_infos(&commands)
            .wait_semaphore_infos(wait)
            .signal_semaphore_infos(signal);
        unsafe {
            device.end_command_buffer(self.cmd)?;
            self.flush(device)?;
            device.queue_submit2(queue, &[submit], self.fence)?;
        }
        self.pending = true;
        Ok(())
    }

    pub fn wait(&mut self, device: &Device) -> Result<(), Error> {
        if self.pending {
            unsafe {
                device.wait_for_fences(&[self.fence], true, u64::MAX)?;
                device.reset_fences(&[self.fence])?;
            }
            self.pending = false;
        }
        Ok(())
    }
}
