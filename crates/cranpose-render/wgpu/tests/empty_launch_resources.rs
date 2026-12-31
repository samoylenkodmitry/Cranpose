#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
use cranpose_render_common::Renderer;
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
        texture_binding_view_dimension: None,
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
    let all_zero = data.as_ref().iter().all(|&byte| byte == 0);
    drop(data);
    assert!(
        all_zero,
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
fn unique_solid_shader(tag: &str, rgb: [f32; 3]) -> cranpose_ui_graphics::RuntimeShader {
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    cranpose_ui_graphics::RuntimeShader::new(&format!(
        "{}\n// {tag}-{}-{seq}\n@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n    return vec4<f32>({:.3}, {:.3}, {:.3}, 1.0);\n}}",
        cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL,
        std::process::id(),
        rgb[0],
        rgb[1],
        rgb[2],
    ))
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn center_rgba(pixels: &[u8], width: usize, height: usize) -> [u8; 4] {
    let at = ((height / 2) * width + (width / 2)) * 4;
    pixels[at..at + 4].try_into().expect("rgba pixel")
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn a_setup_with_no_record_builds_the_common_pipelines_and_its_first_frame_draws() {
    use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::a_setup_with_no_record_builds_the_common_pipelines_and_its_first_frame_draws",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    support::wait_for_background_compiler_idle();
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();
    let _cache = support::TempCacheToggle::new("no-record-setup.bin");
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();
    assert_eq!(
        pipelines_created(),
        inline_before,
        "a setup with no record compiles nothing on the caller thread"
    );
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "a setup with no record does not know its first screen and builds the common pipelines off-frame"
    );
    let first = support::capture_graph(&mut renderer, &text_page(), WIDTH, HEIGHT);
    drop(renderer);
    assert!(
        support::distinct_colors(&first.pixels) > 1,
        "the first frame of a launch with no record draws its content"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn first_job_queued_starts_first_worker_off_frame_and_builds_recorded_screen() {
    use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};

    let _lock = support::gpu_test_lock();
    let cache = support::TempCacheToggle::new("first-job-recorded.bin");
    let page = text_page();
    let mut first =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let expected = support::capture_graph_settled(&mut first, &page, WIDTH, HEIGHT);
    drop(first);
    assert!(
        std::fs::read(&cache.path).is_ok_and(|bytes| !bytes.is_empty()),
        "first launch must record its first screen on drop"
    );

    support::wait_for_background_compiler_idle();
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();
    let mut relaunch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();
    assert_eq!(
        pipelines_created(),
        inline_before,
        "recorded first screen setup must compile nothing on the caller thread"
    );
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "first recorded job queued off-frame must start the first worker and build off-frame"
    );
    let actual = support::capture_graph(&mut relaunch, &page, WIDTH, HEIGHT);
    drop(relaunch);
    assert_eq!(actual.pixels, expected.pixels);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn start_threaded_beside_locked(
    width: u32,
    height: u32,
) -> Option<(
    cranpose_render_wgpu::WgpuRenderer,
    std::sync::mpsc::Receiver<()>,
)> {
    let Ok((mut renderer, target)) = crate::present_runtime_contract::threaded_parts_beside_locked(
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ) else {
        return None;
    };
    let (wake_tx, wake_rx) = std::sync::mpsc::channel();
    renderer
        .init_gpu_threaded(
            target,
            std::sync::Arc::new(move || {
                if wake_tx.send(()).is_err() {
                    // Receiver dropped after the test completed.
                }
            }),
            None,
            None,
        )
        .expect("present thread must spawn");
    let ack = renderer
        .present_thread()
        .and_then(|t| {
            t.send_attach_offscreen_unacked_for_tests(
                width,
                height,
                cranpose_render_wgpu::TestImages::Fresh,
            )
        })
        .expect("threaded runtime must accept offscreen attach");
    ack.recv_timeout(std::time::Duration::from_secs(10))
        .expect("offscreen attach must ack");
    // The present thread queued the startup warm-ups of a launch with no
    // record; the UI thread starts them, and the test starts once they landed.
    assert_eq!(
        renderer.drain_present_returns(),
        0,
        "no frame returns before the first one"
    );
    support::settle_startup_warm_ups(&mut renderer);
    Some((renderer, wake_rx))
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn wait_presented(
    renderer: &mut cranpose_render_wgpu::WgpuRenderer,
    wake_rx: &std::sync::mpsc::Receiver<()>,
    target: u64,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, presented, _) = renderer
            .present_thread()
            .expect("threaded renderer")
            .status_snapshot_for_tests();
        if presented >= target {
            return;
        }
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!rem.is_zero(), "timed out waiting for present #{target}");
        if wake_rx
            .recv_timeout(rem.min(std::time::Duration::from_millis(20)))
            .is_err()
        {
            // Poll again until the deadline elapses.
        }
    }
}

// Waits until the thread returned a frame that nobody drained yet. The thread counts a frame as
// presented a moment before it returns the frame, so the count alone does not say that it is here.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn wait_returned(renderer: &cranpose_render_wgpu::WgpuRenderer) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !renderer.frame_credit_returned() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for a returned frame"
        );
        std::thread::yield_now();
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn drain_returned(renderer: &mut cranpose_render_wgpu::WgpuRenderer) -> usize {
    wait_returned(renderer);
    renderer.drain_present_returns()
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn demand_during_frame_and_spread_demand_never_spawn_on_render_thread() {
    use cranpose_render_wgpu::{
        PublishOutcome, WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    let _lock = support::gpu_test_lock();
    // Row 3a (threaded): demand on `cranpose-present` with zero live workers
    // leaves the job pending without spawning until UI `drain_present_returns`
    // starts the sole first worker with no extra host call.
    if let Some((mut threaded, wake_rx)) = start_threaded_beside_locked(64, 64) {
        support::wait_for_background_compiler_idle();
        let shader_t = unique_solid_shader("threaded-in-frame", [0.0, 0.8, 0.4]);
        let page_t =
            crate::offscreen_shader_layers::page(&shader_t, CompositingStrategy::Offscreen, 0.5);
        let inline_t = pipelines_created();
        let off_t = pipelines_created_off_frame();
        threaded.scene_mut().describe(&page_t);
        assert_eq!(threaded.publish_frame(64, 64), PublishOutcome::Published);
        wait_presented(&mut threaded, &wake_rx, 1);
        assert!(
            background_compiles_in_flight() > 0,
            "present thread must keep first queued job pending without starting workers"
        );
        assert_eq!(pipelines_created(), inline_t);
        assert_eq!(pipelines_created_off_frame(), off_t);
        assert_eq!(drain_returned(&mut threaded), 1);
        support::wait_for_background_compiler_idle();
        assert_eq!(pipelines_created(), inline_t);
        assert!(
            pipelines_created_off_frame() > off_t,
            "threaded renderer must compile queued shaders off-frame after drain"
        );
        threaded.shutdown_present_runtime();
    }

    let cache = support::TempCacheToggle::new("in-frame-spread.bin");
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::settle_startup_warm_ups(&mut renderer);

    let shader_a = unique_solid_shader("in-frame-a", [0.0, 1.0, 0.0]);
    let page_a =
        crate::offscreen_shader_layers::page(&shader_a, CompositingStrategy::Offscreen, 0.5);
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();

    // Row 3b (sync): `capture_graph` starts the sole first worker off-frame
    // after submit/readback with no extra host call.
    support::capture_graph(&mut renderer, &page_a, 64, 64);
    support::wait_for_background_compiler_idle();
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "sync capture must auto-start off-frame compilation"
    );
    let settled = support::capture_graph_settled(&mut renderer, &page_a, 64, 64);
    drop(renderer);
    assert_eq!(pipelines_created(), inline_before);
    assert_eq!(center_rgba(&settled.pixels, 64, 64), [0, 255, 0, 255]);
    assert!(cache.path.exists());

    // Row 4: a fresh renderer with a recorded cache starts the primary worker
    // off-frame with `spread == false`. Its first frame holding fresh shaders
    // flips `spread` false -> true inside `finish_frame` while the primary
    // worker is alive and must never trigger `SpawnPlan` on the render thread.
    let inline_relaunch = pipelines_created();
    let off_frame_relaunch = pipelines_created_off_frame();
    let mut relaunch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let spread_page = offscreen_shader_strip_page(
        "in-frame-spread",
        4,
        Some(cranpose_render_common::graph::CachePolicy::Offscreen),
    );
    let guard_b = WorkerSpawnFailureGuard::install_on_current_thread();
    support::capture_graph(&mut relaunch, &spread_page, 64, 64);
    assert_eq!(
        guard_b.rejected_spawns(),
        0,
        "finish_frame spread_demand with a live primary worker must never spawn on the render thread"
    );
    drop(guard_b);

    let settled_spread = support::capture_graph_settled(&mut relaunch, &spread_page, 64, 64);
    assert!(!settled_spread.pixels.is_empty());
    support::wait_for_background_compiler_idle();
    drop(relaunch);
    assert_eq!(pipelines_created(), inline_relaunch);
    assert!(pipelines_created_off_frame() > off_frame_relaunch);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn failed_worker_spawn_builds_queued_pipelines_and_recovers_on_same_renderer() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    let _lock = support::gpu_test_lock();
    let guard = WorkerSpawnFailureGuard::install();
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");

    let first_shader = unique_solid_shader("spawn-fail-1", [0.0, 1.0, 0.0]);
    let first_page =
        crate::offscreen_shader_layers::page(&first_shader, CompositingStrategy::Offscreen, 0.5);
    let first_frame = support::capture_graph_settled(&mut renderer, &first_page, 64, 64);
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "failed worker launch must not leave queued compiles stuck in flight"
    );
    assert_eq!(
        center_rgba(&first_frame.pixels, 64, 64),
        [0, 255, 0, 255],
        "pipeline queued during failed worker spawn must still build and render"
    );

    // Keep the exact same renderer: once spawning works again, a new shader
    // queues and compiles off-frame without replacing the renderer.
    drop(guard);
    support::wait_for_background_compiler_idle();
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();
    let second_shader = unique_solid_shader("spawn-fail-2", [0.0, 0.0, 1.0]);
    let second_page =
        crate::offscreen_shader_layers::page(&second_shader, CompositingStrategy::Offscreen, 0.5);
    support::capture_graph(&mut renderer, &second_page, 64, 64);
    support::wait_for_background_compiler_idle();
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "same renderer must resume compiling off-frame once thread creation succeeds"
    );
    let second_frame = support::capture_graph_settled(&mut renderer, &second_page, 64, 64);
    drop(renderer);
    assert_eq!(
        center_rgba(&second_frame.pixels, 64, 64),
        [0, 0, 255, 255],
        "fresh shader must render on the same renderer after spawning recovers"
    );
    assert_eq!(
        pipelines_created(),
        inline_before,
        "recovered renderer must compile the fresh shader off-frame, not inline"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn cached_glyph_card_page(node_id: usize, with_text: bool) -> LayerNode {
    use cranpose_core::NodeId;
    use cranpose_render_common::graph::{CachePolicy, RenderNode};
    use cranpose_ui_graphics::CompositingStrategy;

    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let card_rect = Rect {
        x: 8.0,
        y: 6.0,
        width: 144.0,
        height: 36.0,
    };
    let mut children = vec![support::solid_rect(
        Rect::from_size(Size::new(card_rect.width, card_rect.height)),
        Color(0.15, 0.25, 0.45, 1.0),
    )];
    if with_text {
        children.push(support::text_node(
            43,
            "Cranpose",
            Rect {
                x: 8.0,
                y: 6.0,
                width: 128.0,
                height: 24.0,
            },
            16.0,
        ));
    }
    let mut card = shared_test_support::layer_node(
        card_rect,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        children,
    );
    card.node_id = Some(NodeId(node_id));
    card.cache_policy = CachePolicy::Offscreen;
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![
            support::solid_rect(frame, Color::BLACK),
            RenderNode::Layer(Box::new(card)),
        ],
    )
}

// Leaves the record of a launch whose first screen drew a card and no text:
// a later launch builds that screen's pipelines and finds its glyph pipelines
// cold, where a launch with no record builds them as it starts.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn seed_first_screen_without_text() {
    let mut seed =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let card = cached_glyph_card_page(41, false);
    drop(support::capture_graph_settled(
        &mut seed, &card, WIDTH, HEIGHT,
    ));
    drop(seed);
    support::wait_for_background_compiler_idle();
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn cached_glyph_layer_recovers_after_worker_spawn_rollback() {
    use cranpose_render_wgpu::{WorkerSpawnFailureGuard, background_compiles_in_flight};

    let _lock = support::gpu_test_lock();
    // A launch with no record builds the glyph pipelines as it starts: the
    // last launch recorded a first screen with no text, so they stay cold.
    let _cache = support::TempCacheToggle::new("cached-glyph-rollback.bin");
    seed_first_screen_without_text();
    let guard = WorkerSpawnFailureGuard::install();
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    // Prime shape and offscreen blit inline first so only the glyph pipeline is cold.
    let primer = cached_glyph_card_page(41, false);
    drop(support::capture_graph_settled(
        &mut renderer,
        &primer,
        WIDTH,
        HEIGHT,
    ));
    let rejected_before = guard.rejected_spawns();

    let glyph_page = cached_glyph_card_page(42, true);
    let first = support::capture_graph(&mut renderer, &glyph_page, WIDTH, HEIGHT);
    assert!(
        guard.rejected_spawns() > rejected_before,
        "cold glyph draw must attempt and fail off-frame worker spawn"
    );
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "spawn rollback must clear queued glyph compile"
    );
    assert!(
        first.stats.is_some_and(|stats| stats.layer_cache_size > 0),
        "offscreen glyph layer must be stored in the layer cache during frame 1"
    );

    let settled = support::capture_graph_settled(&mut renderer, &glyph_page, WIDTH, HEIGHT);
    drop(renderer);
    drop(guard);

    let mut reference = support::headless_renderer_beside_locked().expect("GPU required");
    reference.scene_mut().describe(&glyph_page);
    let expected = reference
        .capture_frame(WIDTH, HEIGHT)
        .expect("inline glyph capture");
    assert!(
        support::distinct_colors(&settled.pixels) > 2,
        "cached glyph layer must recover visible glyphs after worker spawn rollback"
    );
    assert_eq!(
        settled.pixels, expected.pixels,
        "recovered cached glyph layer must match inline rendering pixel-for-pixel"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn two_distant_rects_page(size: u32, left_color: Color) -> LayerNode {
    let frame = Rect::from_size(Size::new(size as f32, size as f32));
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![
            support::solid_rect(frame, Color::BLACK),
            support::solid_rect(
                Rect {
                    x: 8.0,
                    y: 8.0,
                    width: 16.0,
                    height: 16.0,
                },
                left_color,
            ),
            support::solid_rect(
                Rect {
                    x: 96.0,
                    y: 96.0,
                    width: 16.0,
                    height: 16.0,
                },
                Color(0.0, 1.0, 0.0, 1.0),
            ),
        ],
    )
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn warm_up_queued_on_needs_whole_rejected_frame_starts_and_lands() {
    use cranpose_render_wgpu::{
        CancelReason, PresentOutcome, WorkerSpawnFailureGuard, background_compiles_in_flight,
        pipelines_created, pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::warm_up_queued_on_needs_whole_rejected_frame_starts_and_lands",
    ) {
        return;
    }
    let size = 128u32;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let _lock = support::gpu_test_lock();
    let guard = WorkerSpawnFailureGuard::install();
    let mut renderer = support::headless_renderer_compiling_in_background_for_beside_locked(format)
        .expect("GPU required");
    let device = renderer.try_device().expect("device").clone();
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST
        | wgpu::TextureUsages::TEXTURE_BINDING;
    let (tex0, view0) = support::render_target(&device, size, size, format, usage);
    let (tex1, view1) = support::render_target(&device, size, size, format, usage);
    let (untracked_tex, untracked_view) =
        support::render_target(&device, size, size, format, usage);

    renderer
        .scene_mut()
        .describe(&two_distant_rects_page(size, Color::RED));
    let mut held = 0u32;
    for step in 0..16u32 {
        let (tex, view, index) = if step % 2 == 0 {
            (&tex0, &view0, 0)
        } else {
            (&tex1, &view1, 1)
        };
        support::draw_settled(&mut renderer, |renderer| {
            renderer.render_swapchain_image_for_tests(tex, view, index, 2, step >= 2)
        })
        .expect("priming swapchain frame renders");
        let still = renderer
            .last_frame_stats()
            .is_some_and(|stats| stats.pipelines_settled() && stats.repainted_pixels == 0);
        held = if still { held + 1 } else { 0 };
        if held == 2 {
            break;
        }
    }
    assert_eq!(held, 2, "both swapchain images must hold the settled page");
    drop(guard);

    renderer
        .scene_mut()
        .describe(&two_distant_rects_page(size, Color::BLUE));
    let culled_packet = renderer
        .build_frame_packet_for_tests(size, size)
        .expect("updated scene builds a culled window packet");

    let warm_shader = unique_solid_shader("needs-whole-warm-up", [1.0, 0.0, 0.0]);
    let off_before = pipelines_created_off_frame();
    let inline_before = pipelines_created();
    cranpose_ui_graphics::request_shader_warm_ups([warm_shader.clone()]);

    let outcome = renderer
        .render_held_packet_for_tests(&untracked_tex, &untracked_view, size, size, culled_packet)
        .expect("NeedsWhole rejection is a cancel outcome");
    assert_eq!(
        outcome,
        PresentOutcome::Cancelled(CancelReason::NeedsWhole),
        "culled window packet on an untracked image must reject with NeedsWhole"
    );

    // Wait without calling `wait_for_background_pipelines` so this proves the
    // rejected frame itself transferred `frame_needs_start` and started work.
    support::wait_for_background_compiler_idle();
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "warm-up queued on rejected frame must complete"
    );
    assert!(
        pipelines_created_off_frame() > off_before,
        "warm-up queued before NeedsWhole rejection must compile off-frame"
    );
    let page =
        crate::offscreen_shader_layers::page(&warm_shader, CompositingStrategy::Offscreen, 0.5);
    renderer.scene_mut().describe(&page);
    let settled = support::settle(|| {
        let captured = renderer.capture_frame(64, 64).expect("shader capture");
        let stats = renderer.last_frame_stats().expect("frame statistics");
        (stats, captured)
    });
    drop(renderer);
    assert_eq!(
        pipelines_created(),
        inline_before,
        "warmed shader must not compile inline after NeedsWhole rejection"
    );
    assert_eq!(
        center_rgba(&settled.pixels, 64, 64),
        [255, 0, 0, 255],
        "warmed shader must draw its pixels"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn worker_spawn_failure_keeps_compiles_off_render_thread_when_first_worker_is_running() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    let _lock = support::gpu_test_lock();
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    // Prime one demanded compile off-frame so the sole first worker is alive
    // before injecting secondary thread spawn failures.
    let primer_shader = unique_solid_shader("first-worker-prime", [0.2, 0.2, 0.2]);
    let primer_page =
        crate::offscreen_shader_layers::page(&primer_shader, CompositingStrategy::Offscreen, 0.5);
    support::capture_graph_settled(&mut renderer, &primer_page, 64, 64);
    support::wait_for_background_compiler_idle();

    let guard = WorkerSpawnFailureGuard::install();
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();
    let shader = unique_solid_shader("first-worker-fallback", [1.0, 0.5, 0.0]);
    let page = crate::offscreen_shader_layers::page(&shader, CompositingStrategy::Offscreen, 0.5);
    let settled = support::capture_graph_settled(&mut renderer, &page, 64, 64);
    drop(guard);
    drop(renderer);

    assert_eq!(
        background_compiles_in_flight(),
        0,
        "first worker must drain all queued compiles"
    );
    assert_eq!(
        pipelines_created(),
        inline_before,
        "shader queued while the first worker is alive must not compile on the render thread"
    );
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "first worker must drain queued compiles off-frame when further thread creation fails"
    );
    let center = center_rgba(&settled.pixels, 64, 64);
    assert_eq!(center[0], 255);
    assert!(center[1].abs_diff(128) <= 2, "got {center:?}");
    assert_eq!(center[2], 0);
    assert_eq!(center[3], 255);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn persistence_dirty_activates_watcher_off_frame_and_writes_after_quiet() {
    use cranpose_render_wgpu::{PublishOutcome, pipeline_disk_cache::QuietClock};

    let _lock = support::gpu_test_lock();
    let clock = QuietClock::install();
    let cache = support::TempCacheToggle::new("persist-dirty-bg.bin");
    let Some((mut renderer, wake_rx)) = start_threaded_beside_locked(WIDTH, HEIGHT) else {
        return;
    };
    renderer.scene_mut().describe(&text_page());
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    wait_presented(&mut renderer, &wake_rx, 1);
    assert!(!cache.path.exists());
    assert_eq!(drain_returned(&mut renderer), 1);
    support::wait_for_background_compiler_idle();
    let (rev, _) = clock.wait_until_settled_quiet_wait();
    assert!(!cache.path.exists());
    clock.expire(rev);
    clock.wait_until_persisted(rev);
    assert!(std::fs::read(&cache.path).is_ok_and(|bytes| !bytes.is_empty()));
    renderer.shutdown_present_runtime();
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn inline_renderer_records_pipelines_without_spawning_persist_thread() {
    use cranpose_render_wgpu::{WorkerSpawnFailureGuard, pipelines_created};

    let _lock = support::gpu_test_lock();
    let cache = support::TempCacheToggle::new("inline-no-spawn.bin");
    let guard = WorkerSpawnFailureGuard::install_on_current_thread();
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph(&mut renderer, &empty_page(), WIDTH, HEIGHT);
    assert_eq!(
        guard.rejected_spawns(),
        0,
        "empty inline frame must not spawn cranpose-pl-cache"
    );
    let before = pipelines_created();
    support::capture_graph(&mut renderer, &text_page(), WIDTH, HEIGHT);
    assert!(pipelines_created() > before);
    assert_eq!(
        guard.rejected_spawns(),
        1,
        "inline frame defers persistence activation to one post-submit attempt instead of spawning per recorded pipeline"
    );
    // The startup warm-ups may have written the cache file already; the drop
    // writes the first frame's records into it.
    drop(renderer);
    assert_eq!(
        guard.rejected_spawns(),
        1,
        "dropping a dirty dormant inline renderer flushes synchronously without spawning a thread"
    );
    assert!(
        std::fs::read(&cache.path).is_ok_and(|bytes| !bytes.is_empty()),
        "dirty inline cache must persist on drop"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn idle_warm_up_workers_exit_without_blocking_later_demand() {
    use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};
    use cranpose_ui_graphics::CompositingStrategy;

    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("idle-exit-warm.bin");
    let mut seed =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut seed, &text_page(), WIDTH, HEIGHT);
    drop(seed);

    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::settle_startup_warm_ups(&mut renderer);

    let later = unique_solid_shader("idle-later", [0.0, 1.0, 1.0]);
    let page = crate::offscreen_shader_layers::page(&later, CompositingStrategy::Offscreen, 0.5);
    let inline_before = pipelines_created();
    let off_before = pipelines_created_off_frame();
    support::capture_graph(&mut renderer, &page, 64, 64);
    support::wait_for_background_compiler_idle();
    assert!(
        pipelines_created_off_frame() > off_before,
        "post-idle demand must auto-start off-frame compilation"
    );
    let settled = support::capture_graph_settled(&mut renderer, &page, 64, 64);
    drop(renderer);
    assert_eq!(pipelines_created(), inline_before);
    assert_eq!(center_rgba(&settled.pixels, 64, 64), [0, 255, 255, 255]);
}

// The frames in a row with no compile after which an idle compiler lets go
// (`RELEASE_AFTER_IDLE_FRAMES` of the compiler's worker pool).
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
const RELEASE_AFTER_IDLE_FRAMES: u32 = 300;

// A renderer that compiled a unique shader in the background, with that
// compile landed: its threads and its parsed modules are still there.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn compiled_in_background(tag: &str) -> support::LockedRenderer {
    use cranpose_ui_graphics::CompositingStrategy;

    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let shader = unique_solid_shader(tag, [1.0, 0.0, 1.0]);
    let page = crate::offscreen_shader_layers::page(&shader, CompositingStrategy::Offscreen, 0.5);
    let settled = support::capture_graph_settled(&mut renderer, &page, 64, 64);
    assert_eq!(
        center_rgba(&settled.pixels, 64, 64),
        [255, 0, 255, 255],
        "the compiled shader draws"
    );
    support::wait_for_background_compiler_idle();
    assert!(
        cranpose_render_wgpu::parsed_shaders_held()
            && cranpose_render_wgpu::background_compile_threads() > 0,
        "a landed compile leaves its threads and its parsed modules"
    );
    renderer
}

// Draws the frames after which an idle compiler lets go.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn draw_idle_frames(renderer: &mut support::LockedRenderer) {
    let device = renderer.try_device().expect("GPU device").clone();
    let (texture, view) = support::render_target(
        &device,
        64,
        64,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    for _ in 0..RELEASE_AFTER_IDLE_FRAMES {
        assert_eq!(
            renderer.render_into(&texture, &view),
            Ok(cranpose_render_wgpu::PresentOutcome::Presented),
            "every frame draws"
        );
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn an_idle_compiler_lets_go_after_frames_with_no_compile_and_never_after_time_alone() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("idle-frames.bin");
    let mut renderer = compiled_in_background("idle-frames");
    let threads = cranpose_render_wgpu::background_compile_threads();
    support::pause(std::time::Duration::from_millis(2400));
    assert!(
        cranpose_render_wgpu::parsed_shaders_held()
            && cranpose_render_wgpu::background_compile_threads() == threads,
        "time with no frame releases nothing"
    );
    draw_idle_frames(&mut renderer);
    assert!(
        support::compiler_lets_go_within(std::time::Duration::from_secs(2), |left| left <= 1),
        "frames with no compile let the warm-up threads and the parsed modules go"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn a_resting_renderer_lets_its_idle_compiler_go() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("idle-rest.bin");
    let mut renderer = compiled_in_background("idle-rest");
    renderer.trim();
    assert!(
        support::compiler_lets_go_within(std::time::Duration::from_millis(500), |left| left <= 1),
        "the rest lets the warm-up threads and the parsed modules go"
    );
    // The renderer lives through the wait: its drop would stop the compiler
    // threads too, and the wait would pass without the rest.
    drop(renderer);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
static HEAP_RELEASES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn count_heap_releases() {
    cranpose_render_wgpu::set_heap_release(|| {
        HEAP_RELEASES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn heap_releases() -> usize {
    HEAP_RELEASES.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn the_heap_goes_back_once_after_each_batch_of_compiles() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("heap-release.bin");
    count_heap_releases();
    let before = heap_releases();
    let mut batches = Vec::new();
    for (tag, releases) in [("heap-release-1", 1), ("heap-release-2", 2)] {
        let mut renderer = compiled_in_background(tag);
        assert_eq!(heap_releases() - before, releases - 1);
        // The second rest finds nothing new to give back.
        for _ in 0..2 {
            renderer.trim();
            assert!(
                support::compiler_lets_go_within(std::time::Duration::from_millis(500), |left| {
                    // Each renderer keeps one thread.
                    left <= releases && heap_releases() - before == releases
                }),
                "a rest after the compiles gives the heap back once"
            );
            support::pause(std::time::Duration::from_millis(50));
        }
        batches.push(renderer);
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn the_heap_goes_back_once_after_a_start_that_left_no_compiler_thread() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("heap-release-start.bin");
    count_heap_releases();
    let device = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "heap-release-start",
    )
    .expect("GPU required");
    let started = || {
        let mut renderer = support::LockedRenderer::on_device_compiling_in_background(&device);
        support::capture_graph_settled(&mut renderer, &text_page(), WIDTH, HEIGHT);
        draw_idle_frames(&mut renderer);
        support::wait_for_background_compiler_idle();
        draw_idle_frames(&mut renderer);
        renderer
    };
    let wait = std::time::Duration::from_secs(2);
    let first = started();
    assert!(
        support::compiler_lets_go_within(wait, |left| left <= 1),
        "the first renderer's compiler lets go"
    );
    let (threads, before) = (
        cranpose_render_wgpu::background_compile_threads(),
        heap_releases(),
    );
    // This one finds every pipeline of the first.
    let mut renderer = started();
    for _ in 0..2 {
        assert!(
            support::compiler_lets_go_within(wait, |left| {
                left == threads && heap_releases() - before == 1
            }),
            "the frames after the start give the heap back once"
        );
        draw_idle_frames(&mut renderer);
        support::pause(std::time::Duration::from_millis(50));
    }
    drop(first);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn a_rest_during_a_compile_lets_the_compiler_go_once_the_compile_lands() {
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("idle-rest-busy.bin");
    let hold = cranpose_render_wgpu::CompileHoldGuard::install();
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::capture_graph(&mut renderer, &text_page(), WIDTH, HEIGHT);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while hold.held_builds() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the startup compiles start"
        );
        support::pause(std::time::Duration::from_millis(1));
    }
    renderer.trim();
    assert!(
        cranpose_render_wgpu::background_compile_threads() > 0,
        "a rest leaves the compiling threads at work"
    );
    drop(hold);
    support::wait_for_background_compiler_idle();
    assert!(
        support::compiler_lets_go_within(std::time::Duration::from_millis(500), |left| left <= 1),
        "the compiles that land after the rest let the compiler go"
    );
    drop(renderer);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn renderer_drop_skips_unstarted_jobs_and_flushes_dirty_dormant_cache() {
    use cranpose_render_wgpu::{
        PublishOutcome, background_compiles_in_flight, pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::renderer_drop_skips_unstarted_jobs_and_flushes_dirty_dormant_cache",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    let cache = support::TempCacheToggle::new("drop-unstarted.bin");
    let Some((mut renderer, wake_rx)) = start_threaded_beside_locked(64, 64) else {
        return;
    };
    support::wait_for_background_compiler_idle();
    let shader = unique_solid_shader("drop-unstarted-shader", [1.0, 0.0, 1.0]);
    let mut page =
        crate::offscreen_shader_layers::page(&shader, CompositingStrategy::Offscreen, 0.5);
    // Include a non-covering rect so the first frame records a drawn shape
    // (marking the dormant cache watcher dirty) while every compile stays
    // unstarted on the background queue until drop.
    page.children.push(support::solid_rect(
        Rect {
            x: 2.0,
            y: 2.0,
            width: 12.0,
            height: 12.0,
        },
        Color(1.0, 0.0, 0.0, 1.0),
    ));
    let off_before = pipelines_created_off_frame();
    renderer.scene_mut().describe(&page);
    assert_eq!(renderer.publish_frame(64, 64), PublishOutcome::Published);
    wait_presented(&mut renderer, &wake_rx, 1);
    assert!(
        background_compiles_in_flight() > 0,
        "unstarted queued compile must be tracked before drop"
    );
    // The startup warm-ups may have written the cache file already; the drop
    // writes the first frame's records into it.
    let written = std::fs::read(&cache.path).ok();
    drop(renderer);
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "dropping a renderer must skip unstarted queued jobs cleanly"
    );
    assert_eq!(
        pipelines_created_off_frame(),
        off_before,
        "unstarted queued jobs must not execute on renderer drop"
    );
    assert!(
        std::fs::read(&cache.path)
            .is_ok_and(|bytes| !bytes.is_empty() && Some(&bytes) != written.as_ref()),
        "dropping a renderer with a dirty dormant cache watcher must flush it to disk"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn offscreen_shader_strip_page(
    tag: &str,
    count: usize,
    cache_policy: Option<cranpose_render_common::graph::CachePolicy>,
) -> LayerNode {
    use cranpose_ui_graphics::CompositingStrategy;

    let strip_width = 64.0 / count as f32;
    let mut children = Vec::with_capacity(count);
    for i in 0..count {
        let shader = unique_solid_shader(tag, [0.1 * i as f32, 0.5, 0.8]);
        let mut node = shared_test_support::layer_node(
            Rect {
                x: i as f32 * strip_width,
                y: 0.0,
                width: strip_width,
                height: 64.0,
            },
            ProjectiveTransform::identity(),
            GraphicsLayer {
                compositing_strategy: CompositingStrategy::Offscreen,
                render_effect: Some(cranpose_ui_graphics::RenderEffect::runtime_shader(shader)),
                ..GraphicsLayer::default()
            },
            Vec::new(),
        );
        if let Some(policy) = cache_policy {
            node.cache_policy = policy;
        }
        children.push(cranpose_render_common::graph::RenderNode::Layer(Box::new(
            node,
        )));
    }
    support::page_graph(64, 64, children)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
fn assert_live_jobs_stay_off_render_thread(
    renderer: &mut cranpose_render_wgpu::WgpuRenderer,
    wake_rx: &std::sync::mpsc::Receiver<()>,
    page: &LayerNode,
    (width, height): (u32, u32),
    presented: &mut u64,
    (total_jobs, live): (u64, u64),
) {
    use cranpose_render_wgpu::{
        PublishOutcome, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };

    let inline_before = pipelines_created();
    let off_before = pipelines_created_off_frame();
    renderer.scene_mut().describe(page);
    assert_eq!(
        renderer.publish_frame(width, height),
        PublishOutcome::Published,
        "re-published degraded frame must be accepted"
    );
    *presented += 1;
    wait_presented(renderer, wake_rx, *presented);
    let inline_delta = pipelines_created() - inline_before;
    assert!(
        inline_delta <= total_jobs.saturating_sub(live),
        "live queued jobs ({live} of {total_jobs}) must keep post-rollback epoch and skip inline compile (built {inline_delta})"
    );
    let _: usize = renderer.drain_present_returns();
    support::wait_for_background_compiler_idle();
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "recovered worker must drain all queued compiles"
    );
    assert!(
        pipelines_created_off_frame() >= off_before + live,
        "recovered worker must finish all {live} live queued jobs off-frame"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn concurrent_spawn_failure_during_threaded_insertion_keeps_live_job_off_render_thread() {
    use cranpose_render_wgpu::{
        PublishOutcome, WorkerSpawnFailureGuard, background_compiles_in_flight,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::concurrent_spawn_failure_during_threaded_insertion_keeps_live_job_off_render_thread",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    let Some((mut renderer, wake_rx)) = start_threaded_beside_locked(64, 64) else {
        return;
    };
    support::wait_for_background_compiler_idle();
    let mut presented = 0u64;

    // Prime shared offscreen composite and rect pipelines inline while zero
    // compiler workers stay alive.
    {
        let _fail = WorkerSpawnFailureGuard::install();
        let primer = unique_solid_shader("race-primer", [0.1, 0.2, 0.3]);
        let primer_page =
            crate::offscreen_shader_layers::page(&primer, CompositingStrategy::Offscreen, 0.5);
        renderer.scene_mut().describe(&primer_page);
        for _ in 0..2 {
            assert_eq!(renderer.publish_frame(64, 64), PublishOutcome::Published);
            presented += 1;
            wait_presented(&mut renderer, &wake_rx, presented);
            assert_eq!(drain_returned(&mut renderer), 1);
        }
    }
    assert_eq!(
        background_compiles_in_flight(),
        0,
        "primer leaves zero queued jobs"
    );

    const SHADERS: u64 = 8;
    let mut saw_live_after_rollback = false;
    for round in 0..64usize {
        let trigger = unique_solid_shader("race-trigger", [0.4, 0.1, 0.2]);
        let trigger_page =
            crate::offscreen_shader_layers::page(&trigger, CompositingStrategy::Offscreen, 0.5);
        renderer.scene_mut().describe(&trigger_page);
        assert_eq!(renderer.publish_frame(64, 64), PublishOutcome::Published);
        presented += 1;
        wait_presented(&mut renderer, &wake_rx, presented);
        wait_returned(&renderer);
        assert!(
            background_compiles_in_flight() > 0,
            "trigger shader must stay queued before drain"
        );

        let race_page = offscreen_shader_strip_page(
            "race-batch",
            usize::try_from(SHADERS).expect("fits"),
            None,
        );
        let fail = WorkerSpawnFailureGuard::install();
        let rejected_before = fail.rejected_spawns();
        renderer.scene_mut().describe(&race_page);
        assert_eq!(renderer.publish_frame(64, 64), PublishOutcome::Published);
        for _ in 0..(round % 4) {
            std::thread::yield_now();
        }
        let drained = renderer.drain_present_returns();
        assert!(drained >= 1, "trigger frame return must drain");
        presented += 1;
        wait_presented(&mut renderer, &wake_rx, presented);
        assert!(
            fail.rejected_spawns() > rejected_before,
            "failed worker spawn must roll back"
        );
        drop(fail);

        let live = background_compiles_in_flight() as u64;
        if live > 0 {
            saw_live_after_rollback = true;
            assert_live_jobs_stay_off_render_thread(
                &mut renderer,
                &wake_rx,
                &race_page,
                (64, 64),
                &mut presented,
                (SHADERS, live),
            );
            break;
        }
        let _fail_drain = WorkerSpawnFailureGuard::install();
        if drained < 2 {
            assert_eq!(drained + drain_returned(&mut renderer), 2);
        }
    }
    assert!(
        saw_live_after_rollback,
        "test must observe at least one live job surviving concurrent spawn failure"
    );
    renderer.shutdown_present_runtime();
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn concurrent_spawn_failure_during_threaded_fixed_pipeline_keeps_live_job_off_render_thread() {
    use cranpose_render_wgpu::{
        PublishOutcome, WorkerSpawnFailureGuard, background_compiles_in_flight,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::concurrent_spawn_failure_during_threaded_fixed_pipeline_keeps_live_job_off_render_thread",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("threaded-fixed-race.bin");
    seed_first_screen_without_text();
    let text_jobs = {
        let Some((mut probe, probe_wake)) = start_threaded_beside_locked(WIDTH, HEIGHT) else {
            return;
        };
        probe.scene_mut().describe(&text_page());
        assert_eq!(
            probe.publish_frame(WIDTH, HEIGHT),
            PublishOutcome::Published
        );
        wait_presented(&mut probe, &probe_wake, 1);
        let jobs = background_compiles_in_flight() as u64;
        probe.shutdown_present_runtime();
        jobs
    };
    assert!(text_jobs > 0, "cold text page must queue fixed pipelines");
    let mut saw_live_fixed = false;
    for round in 0..32usize {
        // Every launch that draws the text page records its glyph pipelines,
        // stand-in draws included, and the next launch builds them ahead.
        // Each round starts after a first screen with no text, so the text
        // page queues them live.
        seed_first_screen_without_text();
        let Some((mut fixed_r, fixed_wake)) = start_threaded_beside_locked(WIDTH, HEIGHT) else {
            return;
        };
        let trigger = unique_solid_shader("fixed-race-trigger", [0.2, 0.3, 0.4]);
        let trigger_page =
            crate::offscreen_shader_layers::page(&trigger, CompositingStrategy::Offscreen, 0.5);
        fixed_r.scene_mut().describe(&trigger_page);
        assert_eq!(
            fixed_r.publish_frame(WIDTH, HEIGHT),
            PublishOutcome::Published
        );
        wait_presented(&mut fixed_r, &fixed_wake, 1);
        wait_returned(&fixed_r);
        let fail = WorkerSpawnFailureGuard::install();
        let rejected_before = fail.rejected_spawns();
        let page = text_page();
        fixed_r.scene_mut().describe(&page);
        assert_eq!(
            fixed_r.publish_frame(WIDTH, HEIGHT),
            PublishOutcome::Published
        );
        for _ in 0..(round % 4) {
            std::thread::yield_now();
        }
        assert!(
            fixed_r.drain_present_returns() >= 1,
            "trigger frame return must drain"
        );
        wait_presented(&mut fixed_r, &fixed_wake, 2);
        assert!(
            fail.rejected_spawns() > rejected_before,
            "failed worker spawn must roll back"
        );
        drop(fail);
        let live = background_compiles_in_flight() as u64;
        if live > 0 {
            saw_live_fixed = true;
            let mut presented = 2u64;
            assert_live_jobs_stay_off_render_thread(
                &mut fixed_r,
                &fixed_wake,
                &page,
                (WIDTH, HEIGHT),
                &mut presented,
                (text_jobs, live),
            );
            fixed_r.shutdown_present_runtime();
            break;
        }
        fixed_r.shutdown_present_runtime();
    }
    assert!(
        saw_live_fixed,
        "test must observe at least one live fixed pipeline surviving concurrent spawn failure"
    );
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
