// Queries and arms the Vulkan HAL device for the Intel Mesa ANV Gen12
// fast-clear path.
pub(crate) fn device_has_anv_fast_clear_bug(device: &wgpu::Device) -> bool {
    #[expect(
        unsafe_code,
        reason = "wgpu exposes Vulkan driver flags only through as_hal"
    )]
    // SAFETY: reads only the immutable driver capability bit from the HAL device.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() };
    hal.is_some_and(|device| device.has_anv_fast_clear_bug())
}

pub(crate) fn arm_pass_clear_rects(device: &wgpu::Device, rects: &[[u32; 4]]) {
    #[expect(
        unsafe_code,
        reason = "wgpu exposes Vulkan HAL pass-clear hooks only through as_hal"
    )]
    // SAFETY: stores scissored clear rects on the HAL device for this thread's next render pass.
    if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() } {
        hal.arm_anv_pass_clear_rects(rects);
    }
}

pub(crate) fn clear_pass_clear_rects(device: &wgpu::Device) {
    #[expect(
        unsafe_code,
        reason = "wgpu exposes Vulkan HAL pass-clear hooks only through as_hal"
    )]
    // SAFETY: clears any unconsumed clear rects stored for this thread.
    if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() } {
        hal.clear_anv_pass_clear_rects();
    }
}
