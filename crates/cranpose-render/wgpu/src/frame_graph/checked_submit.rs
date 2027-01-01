// Whether the GPU takes a submit of what `record` records. A submit that reads
// a destroyed texture or buffer fails.
pub(crate) fn takes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    record: impl FnOnce(&mut wgpu::CommandEncoder),
) -> bool {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&Default::default());
    record(&mut encoder);
    queue.submit([encoder.finish()]);
    pollster::block_on(scope.pop()).is_none()
}
