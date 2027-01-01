use crate::{present_runtime_contract::gpu_target, support};

#[test]
fn alternating_passes_write_only_the_selected_textures() {
    let _lock = support::gpu_test_lock();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let Ok(target) = gpu_target(format) else {
        return;
    };
    let device = &target.device;
    let descriptor = cranpose_render_wgpu::texture_2d_descriptor(
        Some("shadow tile"),
        (1, 1),
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let tiles: Vec<_> = (0..131)
        .map(|_| device.create_texture(&descriptor))
        .collect();
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut clear = |tile: usize, color| {
        let view = tiles[tile].create_view(&Default::default());
        let attachment = support::device::clear_attachment(&view, color);
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(attachment)],
            ..Default::default()
        }));
    };
    for tile in [130, 0, 65, 32, 129, 64] {
        clear(tile, wgpu::Color::WHITE);
    }
    for tile in [64, 0, 129] {
        clear(tile, wgpu::Color::BLACK);
    }
    target.queue.submit([encoder.finish()]);
    for (tile, gray) in [(0, 0), (32, 255), (64, 0), (65, 255), (129, 0), (130, 255)] {
        let pixels = support::read_texture(device, &target.queue, &tiles[tile]);
        assert_eq!(pixels, [gray, gray, gray, 255], "tile {tile}");
    }
}
