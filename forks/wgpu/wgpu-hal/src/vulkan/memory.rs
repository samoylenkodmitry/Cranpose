//! Device memory sub-allocation.
//!
//! Every resource, short-lived or not, sub-allocates from one allocator, so
//! staging and scratch buffers reuse the free space of blocks that already
//! exist instead of holding blocks of their own.

use ash::vk;
use wgpu_sync::Mutex;

pub use gpu_allocator::vulkan::Allocation as MemoryAllocation;

pub(super) struct MemoryAllocators {
    allocator: Mutex<gpu_allocator::vulkan::Allocator>,
}

impl MemoryAllocators {
    pub(super) fn new(
        instance: ash::Instance,
        device: ash::Device,
        physical_device: vk::PhysicalDevice,
        buffer_device_address: bool,
        allocation_sizes: crate::AllocationSizes,
    ) -> Result<Self, gpu_allocator::AllocationError> {
        let allocator =
            gpu_allocator::vulkan::Allocator::new(&gpu_allocator::vulkan::AllocatorCreateDesc {
                instance,
                device,
                physical_device,
                debug_settings: Default::default(),
                buffer_device_address,
                allocation_sizes: allocation_sizes.into(),
            })?;
        Ok(Self {
            allocator: Mutex::new(allocator),
        })
    }

    pub(super) fn allocate(
        &self,
        desc: &gpu_allocator::vulkan::AllocationCreateDesc<'_>,
    ) -> Result<MemoryAllocation, gpu_allocator::AllocationError> {
        self.allocator.lock().allocate(desc)
    }

    pub(super) fn free(
        &self,
        allocation: MemoryAllocation,
    ) -> Result<(), gpu_allocator::AllocationError> {
        self.allocator.lock().free(allocation)
    }

    pub(super) fn generate_report(&self) -> wgt::AllocatorReport {
        let report = self.allocator.lock().generate_report();
        wgt::AllocatorReport {
            allocations: report
                .allocations
                .into_iter()
                .map(|alloc| wgt::AllocationReport {
                    name: alloc.name,
                    offset: alloc.offset,
                    size: alloc.size,
                })
                .collect(),
            blocks: report
                .blocks
                .into_iter()
                .map(|block| wgt::MemoryBlockReport {
                    size: block.size,
                    allocations: block.allocations,
                })
                .collect(),
            total_allocated_bytes: report.total_allocated_bytes,
            total_reserved_bytes: report.total_capacity_bytes,
        }
    }
}
