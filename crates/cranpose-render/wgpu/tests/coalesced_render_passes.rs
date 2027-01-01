use crate::support::{self, device::headless_adapter};

fn request_test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let adapter = headless_adapter(wgpu::Backends::all()).ok()?;
    if adapter.get_info().backend == wgpu::Backend::Noop {
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("coalesced render passes"),
        ..Default::default()
    }))
    .ok()?;
    Some((device, queue))
}

fn make_texture(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&cranpose_render_wgpu::texture_2d_descriptor(
        Some(label),
        (4, 4),
        format,
        usage,
    ))
}

fn color_texture(device: &wgpu::Device, usage: wgpu::TextureUsages) -> wgpu::Texture {
    make_texture(
        device,
        "coalesced color",
        wgpu::TextureFormat::Rgba8Unorm,
        usage,
    )
}

fn depth_texture(device: &wgpu::Device) -> wgpu::Texture {
    make_texture(
        device,
        "coalesced depth",
        wgpu::TextureFormat::Depth16Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    )
}

fn encode_clear_pass(
    encoder: &mut wgpu::CommandEncoder,
    color_view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    store: wgpu::StoreOp,
    depth_view: Option<&wgpu::TextureView>,
) {
    let depth_stencil_attachment = depth_view.map(|view| wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(1.0),
            store: wgpu::StoreOp::Discard,
        }),
        stencil_ops: None,
    });
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("coalesced pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store },
        })],
        depth_stencil_attachment,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
}

fn encode_six_depth_discard_passes(
    device: &wgpu::Device,
) -> (wgpu::Texture, wgpu::Texture, wgpu::CommandBuffer) {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let first = color_texture(device, usage);
    let second = color_texture(device, usage);
    let depth = depth_texture(device);
    let first_view = first.create_view(&wgpu::TextureViewDescriptor::default());
    let second_view = second.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("six passes"),
    });
    for step in 0..3 {
        let ramp = f64::from(step) / 2.0;
        encode_clear_pass(
            &mut encoder,
            &first_view,
            wgpu::LoadOp::Clear(wgpu::Color {
                r: ramp,
                g: 0.0,
                b: 1.0 - ramp,
                a: 1.0,
            }),
            wgpu::StoreOp::Store,
            Some(&depth_view),
        );
        encode_clear_pass(
            &mut encoder,
            &second_view,
            wgpu::LoadOp::Clear(wgpu::Color {
                r: 1.0 - ramp,
                g: 1.0,
                b: 0.0,
                a: 1.0,
            }),
            wgpu::StoreOp::Store,
            Some(&depth_view),
        );
    }
    (first, second, encoder.finish())
}

fn assert_discard_then_load_clears(usage: wgpu::TextureUsages) {
    let Some((device, queue)) = request_test_device() else {
        return;
    };
    let target = color_texture(&device, usage);
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("discard then load"),
    });
    encode_clear_pass(
        &mut encoder,
        &view,
        wgpu::LoadOp::Clear(wgpu::Color {
            r: 1.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        }),
        wgpu::StoreOp::Discard,
        None,
    );
    encode_clear_pass(
        &mut encoder,
        &view,
        wgpu::LoadOp::Load,
        wgpu::StoreOp::Store,
        None,
    );
    queue.submit([encoder.finish()]);
    let pixels = support::read_texture(&device, &queue, &target);
    assert!(
        pixels.iter().all(|&byte| byte == 0),
        "expected discarded target to clear before LoadOp::Load, got {:?}",
        &pixels[..4]
    );
}

#[test]
fn sequential_render_passes_with_discarded_depth_preserve_final_pixels() {
    let Some((device, queue)) = request_test_device() else {
        return;
    };
    let (first, second, commands) = encode_six_depth_discard_passes(&device);
    queue.submit([commands]);

    assert_eq!(
        &support::read_texture(&device, &queue, &first)[..4],
        &[255, 0, 0, 255]
    );
    assert_eq!(
        &support::read_texture(&device, &queue, &second)[..4],
        &[0, 255, 0, 255]
    );
}

#[test]
fn discarded_bindable_target_clears_before_reload_in_same_encoder() {
    assert_discard_then_load_clears(
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
    );
}

#[test]
fn discarded_private_target_clears_before_reload_in_same_encoder() {
    assert_discard_then_load_clears(
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
}

#[cfg(target_os = "macos")]
#[test]
fn metal_coalesces_adjacent_render_passes_into_one_command_buffer() {
    let Some((device, queue)) = request_test_device() else {
        return;
    };
    let created = {
        let counter =
            crate::metal_kept_surface::command_buffer_counter::QueueCounter::attach(&queue);
        let (_first, _second, commands) = encode_six_depth_discard_passes(&device);
        queue.submit([commands]);
        counter.count()
    };
    assert_eq!(
        created, 1,
        "six adjacent Metal render passes should reuse one command buffer, created {created}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn metal_draws_a_window_frame_in_one_command_buffer_and_presents_it_in_another() {
    use crate::metal_kept_surface::{
        MetalSurfaceFixture, acquire_ready, command_buffer_counter::QueueCounter,
    };

    let window = MetalSurfaceFixture::new();
    let frame = acquire_ready(&window.surface);
    let view = frame.texture.create_view(&Default::default());
    let mut encoder = window.device.create_command_encoder(&Default::default());
    let counter = QueueCounter::attach(&window.queue);
    encode_clear_pass(
        &mut encoder,
        &view,
        wgpu::LoadOp::Clear(wgpu::Color::GREEN),
        wgpu::StoreOp::Store,
        None,
    );
    window.queue.submit([encoder.finish()]);
    assert_eq!(counter.count(), 1, "the frame");
    window.queue.present(frame);
    assert_eq!(counter.count(), 2, "the frame and its present");
}
