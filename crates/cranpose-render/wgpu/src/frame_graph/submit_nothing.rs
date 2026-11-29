// A submit with no work, while the page draws no frames: the fence it places
// tells when the GPU has done what the device was handed since the last
// submit, as the link of a pipeline built between frames.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn submit_nothing(queue: &wgpu::Queue) {
    queue.submit([]);
}

// Submits one render pass whose sole job is its load/store ops (such as
// clearing an unwritten host depth view to the far plane).
pub(crate) fn submit_clear_pass(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    descriptor: &wgpu::RenderPassDescriptor<'_>,
) {
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    drop(encoder.begin_render_pass(descriptor));
    queue.submit([encoder.finish()]);
}
