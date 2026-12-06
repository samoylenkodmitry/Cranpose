use cranpose_render_common::graph::{LayerNode, ProjectiveTransform};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, Size};

use crate::{shared_test_support, support};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 48;

fn empty_page() -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        Vec::new(),
    )
}

fn text_page() -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![
            support::solid_rect(frame, Color::BLACK),
            support::text_node(
                11,
                "Cranpose",
                Rect {
                    x: 12.0,
                    y: 12.0,
                    width: 136.0,
                    height: 24.0,
                },
                16.0,
            ),
        ],
    )
}

#[test]
fn empty_screen_defers_text_atlas_and_draws_identical_text_later() {
    let Ok(mut deferred) = support::headless_renderer() else {
        return;
    };
    let empty = support::capture_graph(&mut deferred, &empty_page(), WIDTH, HEIGHT);
    assert_eq!(
        support::distinct_colors(&empty.pixels),
        1,
        "empty page should clear to one uniform background color"
    );
    let after_empty = support::capture_graph(&mut deferred, &text_page(), WIDTH, HEIGHT);
    drop(deferred);

    let Ok(mut immediate) = support::headless_renderer() else {
        return;
    };
    let direct = support::capture_graph(&mut immediate, &text_page(), WIDTH, HEIGHT);
    assert!(
        support::distinct_colors(&after_empty.pixels) > 2,
        "deferred text atlas must draw visible glyphs on first text frame"
    );
    assert_eq!(
        after_empty.pixels, direct.pixels,
        "text drawn after an empty frame must match text drawn on frame 0 byte-for-byte"
    );
}

#[test]
fn lazy_zero_buffer_clears_uninitialized_non_renderable_texture_to_zero() {
    let _lock = support::gpu_test_lock();
    let Ok(adapter) = support::device::headless_adapter(wgpu::Backends::all()) else {
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Lazy Zero Buffer Test Device"),
        ..Default::default()
    }))
    .expect("create test device");

    let width = 256u32;
    let height = 64u32;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Uninitialized Non-Renderable Texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let size_bytes = u64::from(width) * u64::from(height);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Zero Init Readback"),
        size: size_bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: true,
    });
    {
        let mut mapped = readback
            .slice(..)
            .get_mapped_range_mut()
            .expect("map staging readback buffer for fill");
        mapped.copy_from_slice(&vec![0xA5; (width * height) as usize]);
    }
    readback.unmap();

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Read Uninitialized Texture"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        tx.send(result).expect("send map_async result");
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll readback buffer");
    rx.recv()
        .expect("readback channel closed")
        .expect("map readback buffer");
    let data = slice.get_mapped_range().expect("map readback buffer range");
    assert!(
        data.as_ref().iter().all(|&byte| byte == 0),
        "lazy zero_buffer must zero-initialize every texel of an untouched non-renderable texture"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn metal_fresh_device_and_renderer_avoid_eager_zero_and_atlas_allocations() {
    use std::sync::Arc;

    use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, optional_device_features};
    use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice as _};

    let _lock = support::gpu_test_lock();
    let Ok(adapter) = support::device::headless_adapter(wgpu::Backends::METAL) else {
        return;
    };
    let mtl_device =
        MTLCreateSystemDefaultDevice().expect("macOS Metal host must expose a default MTLDevice");
    let before = mtl_device.currentAllocatedSize();

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Empty Launch Budget Device"),
        required_features: optional_device_features(&adapter),
        ..Default::default()
    }))
    .expect("create Metal test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let mut renderer = WgpuRenderer::new(&[]);
    renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
        &adapter,
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Bgra8Unorm,
    ));

    let after = mtl_device.currentAllocatedSize();
    let delta = after.saturating_sub(before);
    assert!(
        delta < 1024 * 1024,
        "fresh Metal device and empty renderer allocated {delta} B (>= 1 MiB); zero_buffer and glyph atlas must stay lazy"
    );
    drop(renderer);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn failed_worker_spawn_builds_queued_pipelines_and_recovers_when_spawning_resumes() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::{CompositingStrategy, RUNTIME_SHADER_PRELUDE_WGSL, RuntimeShader};

    let _lock = support::gpu_test_lock();
    let guard = WorkerSpawnFailureGuard::install();
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");

    let first_shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // spawn-fail-1-{}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.0, 1.0, 0.0, 1.0);
         }}",
        std::process::id()
    ));
    let first_page =
        crate::offscreen_shader_layers::page(&first_shader, CompositingStrategy::Offscreen, 0.5);
    let first_frame = support::capture_graph_settled(&mut renderer, &first_page, 64, 64);
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "failed worker launch must not leave queued compiles stuck in flight"
    );
    let center: [u8; 4] = first_frame.pixels[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4]
        .try_into()
        .expect("rgba pixel");
    assert_eq!(
        center,
        [0u8, 255, 0, 255],
        "pipeline queued during failed worker spawn must still build and render (got {center:?})"
    );

    // Once thread spawning succeeds again, a fresh shader compiles off-frame.
    drop(guard);
    support::wait_for_background_compiler_idle();
    let off_frame_before = pipelines_created_off_frame();
    let second_shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // spawn-fail-2-{}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.0, 0.0, 1.0, 1.0);
         }}",
        std::process::id()
    ));
    let second_page =
        crate::offscreen_shader_layers::page(&second_shader, CompositingStrategy::Offscreen, 0.5);
    let second_frame = support::capture_graph_settled(&mut renderer, &second_page, 64, 64);
    drop(renderer);
    let center2: [u8; 4] = second_frame.pixels[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4]
        .try_into()
        .expect("rgba pixel");
    assert_eq!(
        center2,
        [0u8, 0, 255, 255],
        "fresh shader must render after worker spawning recovers"
    );
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "compiler must resume spawning background threads once thread creation succeeds"
    );
}
