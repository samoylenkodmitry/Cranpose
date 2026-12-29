//! Device memory sub-allocation.
//!
//! Every resource, short-lived or not, sub-allocates from one allocator, so
//! staging and scratch buffers reuse the free space of blocks that already
//! exist instead of holding blocks of their own. A large resource gets a block
//! of its own, which goes back to the driver with it.

mod block;

use alloc::{string::ToString as _, vec::Vec};
use core::{ffi, ops::Range, ptr::NonNull};

use ash::vk;
use wgpu_sync::Mutex;

use self::block::{next_block_size, TakenRanges};

/// The sizes of the blocks that resources share, from the first block of a
/// memory type to the largest, and from where a resource gets its own.
pub(super) struct BlockSizes {
    /// Of memory that the CPU sees, which is all memory of a mobile GPU.
    host: Range<u64>,
    device: Range<u64>,
    dedicated: u64,
}

impl BlockSizes {
    /// The sizes for `hints` on a device that may or may not take dedicated
    /// allocations.
    ///
    /// Resources of other lifetimes stay scattered through a shared block, so
    /// its free space splits into small ranges: on a Mali-G76 with 4 MiB
    /// blocks, a block with 2.9 MiB free held no free 512 KiB range. Each
    /// larger buffer that a frame ring or a glyph arena grew to then took a
    /// new block, and the GL memory the process reports keeps every block it
    /// ever had. So a resource from an eighth of the first block gets its own,
    /// and one below 256 KiB never does.
    pub(super) fn new(hints: &wgt::MemoryHints, dedicated: bool) -> Self {
        const MB: u64 = 1024 * 1024;

        let device = match hints {
            wgt::MemoryHints::Performance => 128 * MB..256 * MB,
            wgt::MemoryHints::MemoryUsage => 8 * MB..64 * MB,
            wgt::MemoryHints::Manual {
                suballocated_device_memory_block_size: sizes,
            } => {
                let start = sizes.start.clamp(MB / 2, 256 * MB);
                start..sizes.end.clamp(start, 256 * MB)
            }
        };
        let half = |size: u64| (size / 2).max(MB / 2);
        let host = half(device.start)..half(device.end);
        Self {
            dedicated: if dedicated {
                (host.start / 8).max(MB / 4)
            } else {
                u64::MAX
            },
            host,
            device,
        }
    }
}

/// Who reads and writes a resource's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MemoryLocation {
    GpuOnly,
    CpuToGpu,
    GpuToCpu,
}

impl MemoryLocation {
    /// The properties of the memory type to look for first, then those that
    /// also do.
    pub(super) fn property_flags(self) -> [vk::MemoryPropertyFlags; 2] {
        use vk::MemoryPropertyFlags as Flags;

        let mapped = Flags::HOST_VISIBLE | Flags::HOST_COHERENT;
        match self {
            Self::GpuOnly => [Flags::DEVICE_LOCAL; 2],
            Self::CpuToGpu => [mapped | Flags::DEVICE_LOCAL, mapped],
            Self::GpuToCpu => [mapped | Flags::HOST_CACHED, mapped],
        }
    }
}

/// The resource that a request is for.
#[derive(Clone, Copy, Debug)]
pub(super) enum MemoryResource {
    Buffer(vk::Buffer),
    Image(vk::Image),
}

pub(super) struct MemoryRequest<'a> {
    pub(super) name: &'a str,
    pub(super) requirements: vk::MemoryRequirements,
    pub(super) location: MemoryLocation,
    pub(super) resource: MemoryResource,
}

/// The memory of one resource: a range of a block, or a block of its own.
#[derive(Debug)]
pub struct MemoryAllocation {
    memory: vk::DeviceMemory,
    offset: u64,
    size: u64,
    mapped: Option<NonNull<ffi::c_void>>,
    properties: vk::MemoryPropertyFlags,
    memory_type: usize,
    block: usize,
}

// SAFETY: the pointer names memory that the allocation's owner alone reads and
// writes, and the block it lies in outlives the allocation.
unsafe impl Send for MemoryAllocation {}
// SAFETY: as above; a shared reference gives out the pointer and nothing else.
unsafe impl Sync for MemoryAllocation {}

impl MemoryAllocation {
    /// # Safety
    ///
    /// The memory may belong to other resources too; only
    /// [`Self::size`] bytes from [`Self::offset`] belong to this one.
    pub unsafe fn memory(&self) -> vk::DeviceMemory {
        self.memory
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// Where the resource starts in the process's memory, if it is mapped.
    pub fn mapped_ptr(&self) -> Option<NonNull<ffi::c_void>> {
        self.mapped
    }

    pub fn memory_properties(&self) -> vk::MemoryPropertyFlags {
        self.properties
    }
}

struct Block {
    memory: vk::DeviceMemory,
    mapped: Option<NonNull<ffi::c_void>>,
    ranges: TakenRanges,
    /// A shared block takes more resources; another one belongs to its first.
    shared: bool,
}

// SAFETY: the pointer names device memory that this block owns.
unsafe impl Send for Block {}

struct MemoryType {
    properties: vk::MemoryPropertyFlags,
    heap_size: u64,
    /// The sizes of a shared block, from the first to the largest.
    block_sizes: Range<u64>,
    /// A slot is empty once its block went back to the driver.
    blocks: Vec<Option<Block>>,
}

impl MemoryType {
    fn shared_blocks(&self) -> impl Iterator<Item = &Block> {
        self.blocks.iter().flatten().filter(|block| block.shared)
    }
}

pub(super) struct MemoryAllocator {
    device: ash::Device,
    /// Resources that take at least this many bytes get dedicated allocations.
    dedicated_bytes: u64,
    buffer_image_granularity: u64,
    /// How many blocks the device may have, those of imported memory included.
    most_blocks: usize,
    buffer_device_address: bool,
    types: Mutex<Vec<MemoryType>>,
}

impl MemoryAllocator {
    pub(super) fn new(
        device: ash::Device,
        memory_properties: &vk::PhysicalDeviceMemoryProperties,
        limits: &vk::PhysicalDeviceLimits,
        buffer_device_address: bool,
        sizes: BlockSizes,
    ) -> Self {
        let heaps = memory_properties.memory_heaps_as_slice();
        let types = memory_properties
            .memory_types_as_slice()
            .iter()
            .map(|memory_type| {
                let properties = memory_type.property_flags;
                let heap_size = heaps[memory_type.heap_index as usize].size;
                let Range { start, end } =
                    if properties.contains(vk::MemoryPropertyFlags::HOST_VISIBLE) {
                        sizes.host.clone()
                    } else {
                        sizes.device.clone()
                    };
                // A small heap has room for several blocks too.
                let largest = heap_size / 8;
                MemoryType {
                    properties,
                    heap_size,
                    block_sizes: start.min(largest)..end.min(largest),
                    blocks: Vec::new(),
                }
            })
            .collect();
        Self {
            device,
            dedicated_bytes: sizes.dedicated,
            buffer_image_granularity: limits.buffer_image_granularity,
            most_blocks: limits.max_memory_allocation_count as usize,
            buffer_device_address,
            types: Mutex::new(types),
        }
    }

    pub(super) fn allocate(
        &self,
        request: &MemoryRequest<'_>,
    ) -> Result<MemoryAllocation, crate::DeviceError> {
        let mut types = self.types.lock();
        // Most devices allow 4096 blocks. An app that holds half of them shares
        // the largest blocks for all that fits into one.
        let blocks: usize = types.iter().map(|each| each.blocks.iter().flatten().count()).sum();
        let crowded = blocks > self.most_blocks / 2;
        let fits = |index: usize, memory_type: &MemoryType, flags| {
            request.requirements.memory_type_bits & (1 << index) != 0
                && memory_type.properties.contains(flags)
        };
        let [preferred, required] = request.location.property_flags();
        let mut failure = None;
        // The memory of one type may run out while another one has room: the
        // device memory that the CPU sees is small on some GPUs.
        for best in [true, false] {
            for (index, memory_type) in types.iter_mut().enumerate() {
                let is_best = fits(index, memory_type, preferred);
                if is_best != best || !(is_best || fits(index, memory_type, required)) {
                    continue;
                }
                match self.allocate_from(memory_type, index, crowded, request) {
                    Err(error @ crate::DeviceError::OutOfMemory) => failure = Some(error),
                    other => return other,
                }
            }
        }
        Err(failure.unwrap_or_else(|| {
            log::error!("No memory type fits {:?}", request.requirements);
            crate::DeviceError::Lost
        }))
    }

    fn allocate_from(
        &self,
        memory_type: &mut MemoryType,
        type_index: usize,
        crowded: bool,
        request: &MemoryRequest<'_>,
    ) -> Result<MemoryAllocation, crate::DeviceError> {
        let vk::MemoryRequirements {
            mut size,
            mut alignment,
            ..
        } = request.requirements;
        if size > memory_type.heap_size {
            return Err(crate::DeviceError::OutOfMemory);
        }
        let held = memory_type
            .shared_blocks()
            .map(|block| block.ranges.size())
            .sum();
        let block_size = if crowded {
            memory_type.block_sizes.end
        } else {
            next_block_size(held, &memory_type.block_sizes)
        };
        let shared = (crowded || size < self.dedicated_bytes) && size <= block_size;
        if shared && matches!(request.resource, MemoryResource::Image(_)) {
            // An image takes whole pages of the device's granularity, so that
            // no buffer lies on one of them.
            alignment = alignment.max(self.buffer_image_granularity);
            size = size.next_multiple_of(self.buffer_image_granularity);
        }

        // The oldest block with room, so that the newest ones empty.
        let placed = if shared {
            memory_type
                .blocks
                .iter_mut()
                .enumerate()
                .filter_map(|(index, block)| Some((index, block.as_mut()?)))
                .filter(|(_, block)| block.shared)
                .find_map(|(index, block)| {
                    let offset = block.ranges.take(size, alignment, request.name)?;
                    Some((index, offset))
                })
        } else {
            None
        };
        let (index, offset) = match placed {
            Some(placed) => placed,
            None => {
                let new_block = |size, shared| {
                    self.new_block(memory_type.properties, type_index, (size, shared), request)
                };
                let mut block = if shared {
                    // A heap that is nearly full may still hold the resource alone.
                    new_block(block_size.max(size), true).or_else(|error| match error {
                        crate::DeviceError::OutOfMemory => new_block(size, false),
                        other => Err(other),
                    })?
                } else {
                    new_block(size, false)?
                };
                let offset = block
                    .ranges
                    .take(size, alignment, request.name)
                    .expect("an empty block holds the resource it was made for");
                let index = match memory_type.blocks.iter().position(Option::is_none) {
                    Some(index) => index,
                    None => {
                        memory_type.blocks.push(None);
                        memory_type.blocks.len() - 1
                    }
                };
                memory_type.blocks[index] = Some(block);
                (index, offset)
            }
        };
        let block = memory_type.blocks[index]
            .as_ref()
            .expect("the block was placed above");
        Ok(MemoryAllocation {
            memory: block.memory,
            offset,
            size,
            // SAFETY: the offset lies inside the block, which is mapped whole.
            mapped: block
                .mapped
                .map(|mapped| unsafe { mapped.byte_add(offset as usize) }),
            properties: memory_type.properties,
            memory_type: type_index,
            block: index,
        })
    }

    fn new_block(
        &self,
        properties: vk::MemoryPropertyFlags,
        type_index: usize,
        (size, shared): (u64, bool),
        request: &MemoryRequest<'_>,
    ) -> Result<Block, crate::DeviceError> {
        let mut info = vk::MemoryAllocateInfo::default()
            .allocation_size(size)
            .memory_type_index(type_index as u32);
        let mut flags = vk::MemoryAllocateFlagsInfo::default()
            .flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        if self.buffer_device_address {
            info = info.push_next(&mut flags);
        }
        let mut dedicated = match request.resource {
            MemoryResource::Buffer(buffer) => vk::MemoryDedicatedAllocateInfo::default().buffer(buffer),
            MemoryResource::Image(image) => vk::MemoryDedicatedAllocateInfo::default().image(image),
        };
        // The driver wants the exact size that it named for the resource.
        if !shared && size >= self.dedicated_bytes && size == request.requirements.size {
            info = info.push_next(&mut dedicated);
        }
        // SAFETY: the size is not zero and the type is one of the device's.
        let memory = unsafe { self.device.allocate_memory(&info, None) }
            .map_err(super::map_host_device_oom_err)?;
        let mapped = if properties.contains(vk::MemoryPropertyFlags::HOST_VISIBLE) {
            // SAFETY: the memory is host visible and was not mapped before.
            let mapped = unsafe {
                self.device
                    .map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            };
            match mapped {
                Ok(mapped) => NonNull::new(mapped),
                Err(error) => {
                    // SAFETY: nothing uses the memory yet.
                    unsafe { self.device.free_memory(memory, None) };
                    // The process has no room for the mapping, or the driver
                    // is out of memory. A smaller block may still fit.
                    log::warn!("Failed to map {size} bytes of device memory: {error}");
                    return Err(crate::DeviceError::OutOfMemory);
                }
            }
        } else {
            None
        };
        Ok(Block {
            memory,
            mapped,
            ranges: TakenRanges::new(size),
            shared,
        })
    }

    pub(super) fn free(&self, allocation: MemoryAllocation) {
        let MemoryAllocation {
            offset,
            memory_type,
            block: index,
            ..
        } = allocation;
        let mut types = self.types.lock();
        let memory_type = &mut types[memory_type];
        let Some(block) = &mut memory_type.blocks[index] else {
            debug_assert!(false, "a resource outlived its block of memory");
            return;
        };
        block.ranges.give_back(offset);
        if !block.ranges.is_empty() {
            return;
        }
        let block_memory = block.memory;
        // One empty block stays, for the buffers that come and go each frame.
        let spare = block.shared
            && memory_type
                .shared_blocks()
                .filter(|block| block.ranges.is_empty())
                .count()
                == 1;
        if !spare {
            // SAFETY: no resource holds a range of the block any more.
            unsafe { self.device.free_memory(block_memory, None) };
            memory_type.blocks[index] = None;
        }
    }

    pub(super) fn generate_report(&self) -> wgt::AllocatorReport {
        let mut report = wgt::AllocatorReport {
            allocations: Vec::new(),
            blocks: Vec::new(),
            total_allocated_bytes: 0,
            total_reserved_bytes: 0,
        };
        let types = self.types.lock();
        for block in types.iter().flat_map(|memory_type| memory_type.blocks.iter().flatten()) {
            let first = report.allocations.len();
            for (name, range) in block.ranges.iter() {
                let size = range.end - range.start;
                report.total_allocated_bytes += size;
                report.allocations.push(wgt::AllocationReport {
                    name: name.to_string(),
                    offset: range.start,
                    size,
                });
            }
            report.total_reserved_bytes += block.ranges.size();
            report.blocks.push(wgt::MemoryBlockReport {
                size: block.ranges.size(),
                allocations: first..report.allocations.len(),
            });
        }
        report
    }
}

impl Drop for MemoryAllocator {
    fn drop(&mut self) {
        let types = self.types.get_mut();
        for block in types
            .iter_mut()
            .flat_map(|memory_type| memory_type.blocks.drain(..).flatten())
        {
            // SAFETY: the device's resources are gone before its allocator.
            unsafe { self.device.free_memory(block.memory, None) };
        }
    }
}

#[cfg(test)]
#[path = "tests/memory_tests.rs"]
mod tests;
