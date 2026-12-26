// A submit with no work, while the page draws no frames: the fence it places
// tells when the GPU has done what the device was handed since the last
// submit, as the link of a pipeline built between frames.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn submit_nothing(queue: &wgpu::Queue) {
    queue.submit([]);
}

// Submits one render pass that `draw` fills, apart from the work of a frame.
// A pass may have no draws: its load and store clear a host's depth view.
pub(crate) fn submit_pass(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    descriptor: &wgpu::RenderPassDescriptor<'_>,
    draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: descriptor.label,
    });
    let mut pass = encoder.begin_render_pass(descriptor);
    draw(&mut pass);
    drop(pass);
    queue.submit([encoder.finish()]);
}
