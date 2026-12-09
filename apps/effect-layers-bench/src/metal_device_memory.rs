// Reads `MTLDevice::currentAllocatedSize` from the renderer's own wgpu Metal device.

// Returns `MTLDevice::currentAllocatedSize` for `device`'s own Metal device,
// or `None` when `device` is not backed by Metal or its HAL device is unavailable.
pub fn metal_device_allocated_bytes(device: &wgpu::Device) -> Option<u64> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use objc2_metal::MTLDevice as _;

        // SAFETY: `device` is a live wgpu device; the HAL guard is read synchronously
        // to query `currentAllocatedSize` and dropped before returning.
        #[expect(unsafe_code, reason = "read-only query on the active Metal HAL device")]
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
        u64::try_from(hal.raw_device().currentAllocatedSize()).ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _: &wgpu::Device = device;
        None
    }
}
