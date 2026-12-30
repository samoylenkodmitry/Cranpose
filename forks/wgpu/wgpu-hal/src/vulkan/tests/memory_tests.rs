use alloc::{vec, vec::Vec};
use core::{ffi, ptr};
use std::sync::Mutex;

use ash::vk::{self, Handle as _, MemoryPropertyFlags as Flags};

use super::{BlockSizes, MemoryAllocator, MemoryLocation, MemoryRequest, MemoryResource};

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const HOST: Flags = Flags::from_raw(
    Flags::DEVICE_LOCAL.as_raw() | Flags::HOST_VISIBLE.as_raw() | Flags::HOST_COHERENT.as_raw(),
);

/// A driver with one heap for each memory type. The handle of its device is
/// its address.
struct Driver {
    state: Mutex<State>,
}

struct State {
    /// The free bytes of each heap.
    free: Vec<u64>,
    /// The memory type and the size of each allocation, by its handle less one.
    allocations: Vec<Option<(usize, u64)>>,
    failed_maps: usize,
}

unsafe extern "system" fn allocate_memory(
    device: vk::Device,
    info: *const vk::MemoryAllocateInfo<'_>,
    _: *const vk::AllocationCallbacks<'_>,
    memory: *mut vk::DeviceMemory,
) -> vk::Result {
    let (driver, info) = unsafe { (&*(device.as_raw() as *const Driver), &*info) };
    let mut state = driver.state.lock().unwrap();
    let heap = info.memory_type_index as usize;
    if state.free[heap] < info.allocation_size {
        return vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
    }
    state.free[heap] -= info.allocation_size;
    state.allocations.push(Some((heap, info.allocation_size)));
    unsafe { *memory = vk::DeviceMemory::from_raw(state.allocations.len() as u64) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn free_memory(
    device: vk::Device,
    memory: vk::DeviceMemory,
    _: *const vk::AllocationCallbacks<'_>,
) {
    let driver = unsafe { &*(device.as_raw() as *const Driver) };
    let mut state = driver.state.lock().unwrap();
    let (heap, size) = state.allocations[memory.as_raw() as usize - 1]
        .take()
        .expect("memory goes back once");
    state.free[heap] += size;
}

unsafe extern "system" fn map_memory(
    device: vk::Device,
    _: vk::DeviceMemory,
    _: vk::DeviceSize,
    _: vk::DeviceSize,
    _: vk::MemoryMapFlags,
    data: *mut *mut ffi::c_void,
) -> vk::Result {
    let driver = unsafe { &*(device.as_raw() as *const Driver) };
    let mut state = driver.state.lock().unwrap();
    if state.failed_maps > 0 {
        state.failed_maps -= 1;
        return vk::Result::ERROR_MEMORY_MAP_FAILED;
    }
    unsafe { *data = ptr::without_provenance_mut(64 * KB as usize) };
    vk::Result::SUCCESS
}

impl Driver {
    fn new(free: &[u64]) -> Self {
        Self {
            state: Mutex::new(State {
                free: free.to_vec(),
                allocations: Vec::new(),
                failed_maps: 0,
            }),
        }
    }

    fn live(&self) -> Vec<(usize, u64)> {
        let state = self.state.lock().unwrap();
        state.allocations.iter().flatten().copied().collect()
    }

    /// An allocator over memory types of `types`, each with the size of its
    /// heap, on a device that allows `most` allocations.
    fn allocator(
        &self,
        types: &[(Flags, u64)],
        most: u32,
        hints: &wgt::MemoryHints,
    ) -> MemoryAllocator {
        let mut properties = vk::PhysicalDeviceMemoryProperties {
            memory_type_count: types.len() as u32,
            memory_heap_count: types.len() as u32,
            ..Default::default()
        };
        for (index, &(flags, size)) in types.iter().enumerate() {
            properties.memory_types[index] = vk::MemoryType {
                property_flags: flags,
                heap_index: index as u32,
            };
            properties.memory_heaps[index].size = size;
        }
        let limits = vk::PhysicalDeviceLimits {
            buffer_image_granularity: 1,
            max_memory_allocation_count: most,
            ..Default::default()
        };
        let device = unsafe {
            ash::Device::load_with(
                |name| match name.to_bytes() {
                    b"vkAllocateMemory" => allocate_memory as *const ffi::c_void,
                    b"vkFreeMemory" => free_memory as *const ffi::c_void,
                    b"vkMapMemory" => map_memory as *const ffi::c_void,
                    _ => ptr::null(),
                },
                vk::Device::from_raw(ptr::from_ref(self) as u64),
            )
        };
        MemoryAllocator::new(
            device,
            &properties,
            &limits,
            false,
            BlockSizes::new(hints, true),
        )
    }
}

fn small_blocks() -> wgt::MemoryHints {
    wgt::MemoryHints::Manual {
        suballocated_device_memory_block_size: 512 * KB..4 * MB,
    }
}

fn buffer(size: u64, location: MemoryLocation) -> MemoryRequest<'static> {
    MemoryRequest {
        name: "buffer",
        requirements: vk::MemoryRequirements {
            size,
            alignment: 256,
            memory_type_bits: u32::MAX,
        },
        location,
        resource: MemoryResource::Buffer(vk::Buffer::null()),
    }
}

#[test]
fn a_resource_takes_the_next_memory_type_when_the_first_is_full() {
    let driver = Driver::new(&[0, 64 * MB]);
    let allocator = driver.allocator(
        &[(Flags::DEVICE_LOCAL, 64 * MB), (HOST, 64 * MB)],
        4096,
        &small_blocks(),
    );
    let held = allocator
        .allocate(&buffer(4 * KB, MemoryLocation::GpuOnly))
        .expect("the second type has room");
    assert_eq!(driver.live(), vec![(1, 512 * KB)]);
    allocator.free(held);
}

#[test]
fn a_block_takes_a_part_of_a_small_heap() {
    let driver = Driver::new(&[32 * MB]);
    let allocator = driver.allocator(&[(HOST, 32 * MB)], 4096, &wgt::MemoryHints::Performance);
    let held = allocator
        .allocate(&buffer(4 * KB, MemoryLocation::CpuToGpu))
        .expect("the heap is empty");
    assert_eq!(driver.live(), vec![(0, 4 * MB)]);
    allocator.free(held);
}

#[test]
fn a_resource_goes_alone_where_no_shared_block_fits() {
    let driver = Driver::new(&[100 * KB]);
    let allocator = driver.allocator(&[(HOST, 64 * MB)], 4096, &small_blocks());
    let held = allocator
        .allocate(&buffer(4 * KB, MemoryLocation::CpuToGpu))
        .expect("100 KB hold 4 KB");
    assert_eq!(driver.live(), vec![(0, 4 * KB)]);
    allocator.free(held);
    assert_eq!(driver.live(), vec![]);
}

#[test]
fn memory_that_does_not_map_goes_back() {
    let driver = Driver::new(&[64 * MB]);
    let allocator = driver.allocator(&[(HOST, 64 * MB)], 4096, &small_blocks());
    driver.state.lock().unwrap().failed_maps = 2;
    let failed = allocator.allocate(&buffer(4 * KB, MemoryLocation::CpuToGpu));
    assert!(matches!(failed, Err(crate::DeviceError::OutOfMemory)));
    assert_eq!(driver.live(), vec![]);
    let held = allocator
        .allocate(&buffer(4 * KB, MemoryLocation::CpuToGpu))
        .expect("the driver maps again");
    allocator.free(held);
}

#[test]
fn an_app_with_many_blocks_shares_them_for_larger_resources() {
    let driver = Driver::new(&[1024 * MB]);
    let allocator = driver.allocator(&[(HOST, 1024 * MB)], 16, &small_blocks());
    let held: Vec<_> = (0..64)
        .map(|_| {
            allocator
                .allocate(&buffer(300 * KB, MemoryLocation::CpuToGpu))
                .expect("the heap has room")
        })
        .collect();
    assert!(driver.live().len() <= 16, "{:?}", driver.live());
    for each in held {
        allocator.free(each);
    }
}
