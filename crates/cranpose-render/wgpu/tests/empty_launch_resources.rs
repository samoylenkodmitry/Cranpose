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

    // Once thread spawning succeeds again, a fresh renderer starts its first
    // worker off-frame and compiles the new shader on that background thread.
    drop(renderer);
    drop(guard);
    support::wait_for_background_compiler_idle();
    let off_frame_before = pipelines_created_off_frame();
    let mut recovered =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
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
    let second_frame = support::capture_graph_settled(&mut recovered, &second_page, 64, 64);
    drop(recovered);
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

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn worker_spawn_failure_keeps_compiles_off_render_thread_when_first_worker_is_running() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::{CompositingStrategy, RUNTIME_SHADER_PRELUDE_WGSL, RuntimeShader};

    let _lock = support::gpu_test_lock();
    // Create the renderer before injecting worker spawn failures so the first
    // compiler worker starts off-frame on the initial warm-up job.
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();

    let guard = WorkerSpawnFailureGuard::install();
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();
    let shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // first-worker-fallback-{}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(1.0, 0.5, 0.0, 1.0);
         }}",
        std::process::id()
    ));
    let page = crate::offscreen_shader_layers::page(&shader, CompositingStrategy::Offscreen, 0.5);
    let settled = support::capture_graph_settled(&mut renderer, &page, 64, 64);
    drop(guard);
    drop(renderer);

    assert_eq!(background_compiles_in_flight(), 0);
    assert_eq!(
        pipelines_created(),
        inline_before,
        "shader queued while the first worker is alive must not compile on the render thread"
    );
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "first worker must drain queued compiles off-frame when further thread creation fails"
    );
    let center: [u8; 4] = settled.pixels[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4]
        .try_into()
        .expect("rgba pixel");
    assert_eq!(center[0], 255);
    assert!(center[1].abs_diff(128) <= 2, "got {center:?}");
    assert_eq!(center[2], 0);
    assert_eq!(center[3], 255);
}

fn sampler_comparison_page(
    size: u32,
    transform: ProjectiveTransform,
    layer: GraphicsLayer,
) -> LayerNode {
    let frame = Rect::from_size(Size::new(size as f32, size as f32));
    let child_bounds = Rect::from_size(Size::new(64.0, 32.0));
    let text = support::text_node(
        41,
        "HIHI",
        Rect {
            x: 4.0,
            y: 4.0,
            width: 56.0,
            height: 24.0,
        },
        18.0,
    );
    let child = shared_test_support::layer_node(child_bounds, transform, layer, vec![text]);
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![
            support::solid_rect(frame, Color::BLACK),
            cranpose_render_common::graph::RenderNode::Layer(Box::new(child)),
        ],
    )
}

fn turned_coverage_stats(in_place: &[u8], offscreen: &[u8]) -> (usize, f64, usize, usize) {
    let mut lit_pixels = 0usize;
    let mut sum_diff = 0u64;
    let mut in_place_mid = 0usize;
    let mut offscreen_mid = 0usize;
    for (lhs, rhs) in in_place
        .as_chunks::<4>()
        .0
        .iter()
        .zip(offscreen.as_chunks::<4>().0.iter())
    {
        if lhs[0] > 0 || rhs[0] > 0 {
            lit_pixels += 1;
            sum_diff += u64::from(lhs[0].abs_diff(rhs[0]));
        }
        if (16..=239).contains(&lhs[0]) {
            in_place_mid += 1;
        }
        if (16..=239).contains(&rhs[0]) {
            offscreen_mid += 1;
        }
    }
    let mean_diff = sum_diff as f64 / lit_pixels.max(1) as f64;
    (lit_pixels, mean_diff, in_place_mid, offscreen_mid)
}

#[test]
fn glyph_atlas_samples_nearest_when_unturned_and_linear_when_turned() {
    let Ok(mut renderer) = support::headless_renderer() else {
        return;
    };
    let size = 96u32;
    let unturned_whole = support::capture_graph(
        &mut renderer,
        &sampler_comparison_page(
            size,
            ProjectiveTransform::translation(12.0, 24.0),
            GraphicsLayer::default(),
        ),
        size,
        size,
    );
    let unturned_subpx = support::capture_graph(
        &mut renderer,
        &sampler_comparison_page(
            size,
            ProjectiveTransform::translation(12.45, 24.45),
            GraphicsLayer::default(),
        ),
        size,
        size,
    );
    assert!(
        support::distinct_colors(&unturned_whole.pixels) > 1,
        "unturned text must draw visible pixels"
    );
    assert_eq!(
        unturned_whole.pixels, unturned_subpx.pixels,
        "unturned glyph quads must use nearest sampling without subpixel blur"
    );

    // Compare an in-place 23-degree turned text layer (sampled directly through
    // the glyph atlas's filtered bind group) against the same text composited
    // from an offscreen surface with linear filtering. Swapping nearest into the
    // turned glyph binding creates staircase aliasing (mean ~35 vs ~12 and far
    // fewer intermediate coverage levels).
    let (sin, cos) = 23f32.to_radians().sin_cos();
    let turned_transform = ProjectiveTransform::from_homogeneous([
        [cos, -sin, 28.0],
        [sin, cos, 20.0],
        [0.0, 0.0, 1.0],
    ]);
    let turned_layer = |strategy| GraphicsLayer {
        rotation_z: 23.0,
        compositing_strategy: strategy,
        ..Default::default()
    };
    let in_place_turned = support::capture_graph(
        &mut renderer,
        &sampler_comparison_page(
            size,
            turned_transform,
            turned_layer(cranpose_ui_graphics::CompositingStrategy::Auto),
        ),
        size,
        size,
    );
    let offscreen_turned = support::capture_graph(
        &mut renderer,
        &sampler_comparison_page(
            size,
            turned_transform,
            turned_layer(cranpose_ui_graphics::CompositingStrategy::Offscreen),
        ),
        size,
        size,
    );
    assert!(support::distinct_colors(&in_place_turned.pixels) > 4);
    assert_eq!(
        in_place_turned
            .stats
            .expect("frame stats recorded")
            .offscreen_acquires,
        0,
        "turned text must draw in place via the glyph atlas sampler"
    );
    assert!(
        offscreen_turned
            .stats
            .expect("frame stats recorded")
            .offscreen_acquires
            >= 1,
        "reference turned text must render through an offscreen surface"
    );
    let (lit_pixels, mean_diff, in_place_mid, offscreen_mid) =
        turned_coverage_stats(&in_place_turned.pixels, &offscreen_turned.pixels);
    assert!(lit_pixels > 0, "turned text must light pixels");
    assert!(
        mean_diff <= 20.0,
        "turned in-place glyph quads must match linear-filtered offscreen text (mean diff {mean_diff:.2} across {lit_pixels} lit pixels)"
    );
    assert!(
        in_place_mid * 100 >= offscreen_mid * 75,
        "turned in-place glyph quads must preserve linear anti-aliased coverage ({in_place_mid} mid-gray pixels vs {offscreen_mid} offscreen)"
    );
}

#[test]
fn cold_text_inside_child_layer_prepares_atlas_before_drawing() {
    let Ok(mut renderer) = support::headless_renderer() else {
        return;
    };
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let child = shared_test_support::layer_node(
        frame,
        ProjectiveTransform::translation(4.0, 2.0),
        GraphicsLayer::default(),
        vec![support::text_node(
            51,
            "Cold",
            Rect {
                x: 8.0,
                y: 8.0,
                width: 120.0,
                height: 24.0,
            },
            16.0,
        )],
    );
    let page = shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![
            support::solid_rect(frame, Color::BLACK),
            cranpose_render_common::graph::RenderNode::Layer(Box::new(child)),
        ],
    );
    let captured = support::capture_graph(&mut renderer, &page, WIDTH, HEIGHT);
    assert!(
        support::distinct_colors(&captured.pixels) > 2,
        "cold text inside a child layer must prepare the glyph atlas ahead of drawing"
    );
}
