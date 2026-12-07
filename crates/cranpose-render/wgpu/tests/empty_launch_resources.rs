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
struct TempCacheToggle {
    dir: std::path::PathBuf,
    path: std::path::PathBuf,
    prev_file: Option<std::ffi::OsString>,
    prev_enabled: Option<std::ffi::OsString>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
impl TempCacheToggle {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};

        use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/test-output")
            .join(format!(
                "cranpose-lifecycle-state-{}-{}-{stamp}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed),
            ));
        std::fs::create_dir_all(&dir).expect("create temp cache dir");
        let path = dir.join(name);
        let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
        let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
        set_debug_toggle_os(
            "CRANPOSE_PIPELINE_DISK_CACHE",
            Some(std::ffi::OsStr::new("1")),
        );
        set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(path.as_os_str()));
        Self {
            dir,
            path,
            prev_file,
            prev_enabled,
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
impl Drop for TempCacheToggle {
    fn drop(&mut self) {
        use cranpose_core::debug_toggles::set_debug_toggle_os;

        set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", self.prev_file.as_deref());
        set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", self.prev_enabled.as_deref());
        let _: Option<()> = std::fs::remove_dir_all(&self.dir).ok();
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn empty_setup_queues_zero_warm_ups_and_spawns_no_threads() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::empty_setup_queues_zero_warm_ups_and_spawns_no_threads",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    support::wait_for_background_compiler_idle();
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();
    let cache = TempCacheToggle::new("empty-setup.bin");
    let thread_guard = WorkerSpawnFailureGuard::install_on_current_thread();
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let frame = support::capture_graph(&mut renderer, &empty_page(), WIDTH, HEIGHT);
    assert_eq!(support::distinct_colors(&frame.pixels), 1);
    assert_eq!(
        thread_guard.rejected_spawns(),
        0,
        "empty setup and empty render must never spawn a compiler or persistence thread"
    );
    assert_eq!(background_compiles_in_flight(), 0);
    assert!(!renderer.has_pending_background_work());
    assert_eq!(pipelines_created(), inline_before);
    assert_eq!(pipelines_created_off_frame(), off_frame_before);
    drop(thread_guard);
    drop(renderer);
    assert!(
        !cache.path.exists(),
        "empty launch with zero pipeline builds must not write a cache file"
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn first_job_queued_starts_first_worker_off_frame_and_builds_recorded_screen() {
    use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};

    let _lock = support::gpu_test_lock();
    let cache = TempCacheToggle::new("first-job-recorded.bin");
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
#[test]
fn demand_during_frame_and_spread_demand_never_spawn_on_render_thread() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, background_compiles_in_flight, pipelines_created,
        pipelines_created_off_frame,
    };
    use cranpose_ui_graphics::CompositingStrategy;

    let _lock = support::gpu_test_lock();
    let cache = TempCacheToggle::new("in-frame-spread.bin");
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();

    let shader_a = unique_solid_shader("in-frame-a", [0.0, 1.0, 0.0]);
    let page_a =
        crate::offscreen_shader_layers::page(&shader_a, CompositingStrategy::Offscreen, 0.5);
    let inline_before = pipelines_created();
    let off_frame_before = pipelines_created_off_frame();

    // Row 3a: demand during a frame with zero live workers must not spawn
    // inside `capture_frame`.
    let guard_a = WorkerSpawnFailureGuard::install_on_current_thread();
    support::capture_graph(&mut renderer, &page_a, 64, 64);
    assert_eq!(
        guard_a.rejected_spawns(),
        0,
        "rendering a frame that queues a shader must not spawn on the render thread"
    );
    assert!(
        background_compiles_in_flight() > 0,
        "queued shader must stay pending rather than being abandoned by an in-frame spawn"
    );
    drop(guard_a);

    let settled = support::capture_graph_settled(&mut renderer, &page_a, 64, 64);
    support::wait_for_background_compiler_idle();
    drop(renderer);
    assert_eq!(pipelines_created(), inline_before);
    assert!(pipelines_created_off_frame() > off_frame_before);
    assert_eq!(center_rgba(&settled.pixels, 64, 64), [0, 255, 0, 255]);
    assert!(cache.path.exists());

    // Row 3b: a fresh renderer with a recorded cache starts the primary worker
    // off-frame with `spread == false`. Its first frame holding fresh shaders
    // flips `spread` false -> true inside `finish_frame` while the primary
    // worker is alive and must never trigger `SpawnPlan` on the render thread.
    let inline_relaunch = pipelines_created();
    let off_frame_relaunch = pipelines_created_off_frame();
    let mut relaunch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let mut busy_children = Vec::new();
    for index in 0..4usize {
        let shader = unique_solid_shader("in-frame-spread", [0.2 * index as f32, 0.4, 0.9]);
        let mut node = shared_test_support::layer_node(
            Rect {
                x: (index * 16) as f32,
                y: 0.0,
                width: 16.0,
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
        node.cache_policy = cranpose_render_common::graph::CachePolicy::Offscreen;
        busy_children.push(cranpose_render_common::graph::RenderNode::Layer(Box::new(
            node,
        )));
    }
    let spread_page = support::page_graph(64, 64, busy_children);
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
    let render_guard = WorkerSpawnFailureGuard::install_on_current_thread();
    support::capture_graph(&mut renderer, &second_page, 64, 64);
    assert_eq!(
        render_guard.rejected_spawns(),
        0,
        "recovery demand inside a frame must not spawn on the render thread"
    );
    assert!(
        renderer.has_pending_background_work(),
        "same renderer must request an off-frame start for new demand after degradation"
    );
    drop(render_guard);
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
    assert!(
        pipelines_created_off_frame() > off_frame_before,
        "same renderer must resume compiling off-frame once thread creation succeeds"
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
    let center = center_rgba(&settled.pixels, 64, 64);
    assert_eq!(center[0], 255);
    assert!(center[1].abs_diff(128) <= 2, "got {center:?}");
    assert_eq!(center[2], 0);
    assert_eq!(center[3], 255);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn persistence_dirty_activates_watcher_off_frame_and_writes_after_quiet() {
    use cranpose_render_wgpu::{WorkerSpawnFailureGuard, pipeline_disk_cache::QuietClock};

    let _lock = support::gpu_test_lock();
    let clock = QuietClock::install();
    let cache = TempCacheToggle::new("persist-dirty-bg.bin");
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    let render_guard = WorkerSpawnFailureGuard::install_on_current_thread();
    support::capture_graph(&mut renderer, &text_page(), WIDTH, HEIGHT);
    assert_eq!(
        render_guard.rejected_spawns(),
        0,
        "recording dirty pipelines on a background frame must not spawn the persistence thread"
    );
    drop(render_guard);

    support::capture_graph_settled(&mut renderer, &text_page(), WIDTH, HEIGHT);
    let (rev, _) = clock.wait_until_settled_quiet_wait();
    assert!(!cache.path.exists());
    clock.expire(rev);
    clock.wait_until_persisted(rev);
    assert!(std::fs::read(&cache.path).is_ok_and(|bytes| !bytes.is_empty()));
    drop(renderer);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn inline_renderer_records_pipelines_without_spawning_persist_thread() {
    use cranpose_render_wgpu::{WorkerSpawnFailureGuard, pipelines_created};

    let _lock = support::gpu_test_lock();
    let cache = TempCacheToggle::new("inline-no-spawn.bin");
    let guard = WorkerSpawnFailureGuard::install_on_current_thread();
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let before = pipelines_created();
    support::capture_graph(&mut renderer, &text_page(), WIDTH, HEIGHT);
    assert!(pipelines_created() > before);
    assert_eq!(
        guard.rejected_spawns(),
        0,
        "inline renderer must not spawn cranpose-pl-cache during setup or pipeline recording"
    );
    assert!(renderer.has_pending_background_work());
    assert!(!cache.path.exists());
    drop(renderer);
    assert_eq!(
        guard.rejected_spawns(),
        0,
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
    use cranpose_render_wgpu::{WorkerSpawnFailureGuard, pipelines_created_off_frame};
    use cranpose_ui_graphics::CompositingStrategy;

    let _lock = support::gpu_test_lock();
    let _cache = TempCacheToggle::new("idle-exit-warm.bin");
    let mut seed =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut seed, &text_page(), WIDTH, HEIGHT);
    drop(seed);

    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();
    // Wait past `WORKER_IDLE_EXIT` (2 s) so startup-only workers exit cleanly.
    support::pause(std::time::Duration::from_millis(2400));

    let later = unique_solid_shader("idle-later", [0.0, 1.0, 1.0]);
    let page = crate::offscreen_shader_layers::page(&later, CompositingStrategy::Offscreen, 0.5);
    let off_before = pipelines_created_off_frame();
    let guard = WorkerSpawnFailureGuard::install_on_current_thread();
    support::capture_graph(&mut renderer, &page, 64, 64);
    assert_eq!(guard.rejected_spawns(), 0);
    assert!(
        renderer.has_pending_background_work(),
        "startup-only primary worker must exit after idle so later demand requests an off-frame start"
    );
    drop(guard);

    let settled = support::capture_graph_settled(&mut renderer, &page, 64, 64);
    drop(renderer);
    assert!(pipelines_created_off_frame() > off_before);
    assert_eq!(center_rgba(&settled.pixels, 64, 64), [0, 255, 255, 255]);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn renderer_drop_skips_unstarted_jobs_and_flushes_dirty_dormant_cache() {
    use cranpose_render_wgpu::{background_compiles_in_flight, pipelines_created_off_frame};
    use cranpose_ui_graphics::CompositingStrategy;

    if support::run_without_requested_warm_ups(
        "empty_launch_resources::renderer_drop_skips_unstarted_jobs_and_flushes_dirty_dormant_cache",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    let cache = TempCacheToggle::new("drop-unstarted.bin");
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();
    let shader = unique_solid_shader("drop-unstarted-shader", [1.0, 0.0, 1.0]);
    let mut page =
        crate::offscreen_shader_layers::page(&shader, CompositingStrategy::Offscreen, 0.5);
    // Include a non-covering rect so the first frame genuinely records a drawn
    // shape (marking the dormant cache watcher dirty) while every compile stays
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
    support::capture_graph(&mut renderer, &page, 64, 64);
    assert!(
        background_compiles_in_flight() > 0,
        "unstarted queued compile must be tracked before drop"
    );
    assert!(!cache.path.exists());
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
        std::fs::read(&cache.path).is_ok_and(|bytes| !bytes.is_empty()),
        "dropping a renderer with a dirty dormant cache watcher must flush it to disk"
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
