use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_render_common::{Renderer, graph::LayerNode};
use cranpose_render_wgpu::{
    CompileHoldGuard, GpuTarget, NextBackend, PresentOutcome, PublishOutcome, TestImages,
    WgpuRenderer,
};

use crate::{
    present_runtime_contract::{HEIGHT, WIDTH, direct_graph, gpu_target, shadowed_child_graph},
    support,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const WARM_DEADLINE: Duration = Duration::from_secs(10);

fn image_config() -> wgpu::SurfaceConfiguration {
    wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        format: FORMAT,
        width: WIDTH,
        height: HEIGHT,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        color_space: wgpu::SurfaceColorSpace::Auto,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    }
}

fn target_or_skip(name: &str) -> Option<GpuTarget> {
    gpu_target(FORMAT)
        .map_err(|error| eprintln!("skipping {name}: headless WGPU init failed: {error}"))
        .ok()
}

// The pixels of a window frame of `graph`, drawn on the calling thread.
fn window_pixels(renderer: &mut WgpuRenderer, target: &GpuTarget, graph: &LayerNode) -> Vec<u8> {
    renderer.scene_mut().describe(graph);
    let config = image_config();
    let (texture, view) =
        support::render_target(&target.device, WIDTH, HEIGHT, FORMAT, config.usage);
    support::render_drawn(renderer, &texture, &view).expect("the window frame draws");
    support::read_texture(&target.device, &target.queue, &texture)
}

#[test]
fn window_frames_keep_their_pictures_while_a_present_thread_warms_beside_them() {
    let _lock = support::gpu_test_lock();
    let Some(target) = target_or_skip("warm present thread") else {
        return;
    };
    let graphs = [direct_graph(), shadowed_child_graph()];
    let mut reference = WgpuRenderer::new(&[support::TEST_FONT]);
    reference.init_gpu_compiling_inline_for_tests(target.clone());
    let expected = graphs
        .each_ref()
        .map(|graph| window_pixels(&mut reference, &target, graph));

    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    renderer.init_gpu_compiling_inline_for_tests(target.clone());
    renderer
        .prepare_present_thread(target.clone(), Arc::new(|| {}), None, None)
        .expect("the present thread starts");
    let deadline = Instant::now() + WARM_DEADLINE;
    let mut frames = 0;
    loop {
        let state = renderer.warm_next_backend(&image_config());
        let graph = frames % graphs.len();
        assert_eq!(
            window_pixels(&mut renderer, &target, &graphs[graph]),
            expected[graph],
            "window frame {frames}, drawn while the thread warms ({state:?}), keeps its picture"
        );
        frames += 1;
        if state == NextBackend::Ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the present thread never got warm"
        );
        std::thread::yield_now();
    }
}

#[test]
fn a_present_thread_keeps_presenting_while_an_inline_renderer_warms_beside_it() {
    let _lock = support::gpu_test_lock();
    let Some(target) = target_or_skip("warm inline renderer") else {
        return;
    };
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    renderer
        .init_gpu_threaded(target.clone(), Arc::new(|| {}), None, None)
        .expect("the present thread starts");
    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Fresh
            )),
        "the present thread takes its test images"
    );
    renderer.prepare_inline(target);
    let graphs = [direct_graph(), shadowed_child_graph()];
    let deadline = Instant::now() + WARM_DEADLINE;
    let (mut published, mut outcomes) = (0, Vec::new());
    loop {
        renderer
            .scene_mut()
            .describe(&graphs[published % graphs.len()]);
        if renderer.publish_frame(WIDTH, HEIGHT) == PublishOutcome::Published {
            published += 1;
        }
        renderer.drain_present_returns_with(&mut |_, outcome, _| outcomes.push(outcome));
        if renderer.warm_next_backend(&image_config()) == NextBackend::Ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the inline renderer never got warm"
        );
        std::thread::yield_now();
    }
    while outcomes.len() < published {
        renderer.drain_present_returns_with(&mut |_, outcome, _| outcomes.push(outcome));
        assert!(Instant::now() < deadline, "the present thread kept frames");
        std::thread::yield_now();
    }
    assert!(published > 0, "frames went to the present thread");
    assert!(
        outcomes
            .iter()
            .all(|outcome| *outcome == PresentOutcome::Presented),
        "every frame published while the inline renderer warmed presented: {outcomes:?}"
    );
}

// How long a held build stays held unless the test lets it go first: a call
// that waits for the build returns only after that.
const HOLD: Duration = Duration::from_secs(1);

// Holds every background build, has `start` begin one in `renderer`, then
// runs `retire`, which lets go of the renderer that builds: it must return
// while the build is still held.
fn retires_without_waiting_for_builds(
    renderer: &mut WgpuRenderer,
    start: impl FnOnce(&mut WgpuRenderer),
    retire: impl FnOnce(&mut WgpuRenderer),
    what: &str,
) {
    let hold = CompileHoldGuard::install();
    let held_before = hold.held_builds();
    start(renderer);
    let deadline = Instant::now() + WARM_DEADLINE;
    while hold.held_builds() == held_before {
        assert!(Instant::now() < deadline, "{what}: no build started");
        std::thread::yield_now();
    }
    let released = Arc::new(AtomicBool::new(false));
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let release = {
        let released = Arc::clone(&released);
        std::thread::spawn(move || {
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = finished.recv_timeout(HOLD) {
                released.store(true, Ordering::Release);
            }
            drop(hold);
        })
    };
    retire(renderer);
    let waited = released.load(Ordering::Acquire);
    drop(done);
    release.join().expect("the hold is let go");
    assert!(
        !waited,
        "{what} waited for a build of the renderer it let go"
    );
}

#[test]
fn a_cancelled_inline_renderer_goes_without_waiting_for_its_builds() {
    let _lock = support::gpu_test_lock();
    let Some(target) = target_or_skip("cancel inline renderer") else {
        return;
    };
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    renderer
        .init_gpu_threaded(target.clone(), Arc::new(|| {}), None, None)
        .expect("the present thread starts");
    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Fresh
            )),
        "the present thread takes its test images"
    );
    renderer.scene_mut().describe(&shadowed_child_graph());
    retires_without_waiting_for_builds(
        &mut renderer,
        |renderer| {
            renderer.prepare_inline(target);
            renderer.warm_next_backend(&image_config());
        },
        WgpuRenderer::cancel_next_backend,
        "cancelling the prepared inline renderer",
    );
}

#[test]
fn a_renderer_given_a_new_device_drops_its_inline_one_without_waiting_for_its_builds() {
    let _lock = support::gpu_test_lock();
    let Some(target) = target_or_skip("replace inline renderer") else {
        return;
    };
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    renderer.init_gpu(target.clone());
    let config = image_config();
    let (texture, view) =
        support::render_target(&target.device, WIDTH, HEIGHT, FORMAT, config.usage);
    retires_without_waiting_for_builds(
        &mut renderer,
        |renderer| {
            renderer.scene_mut().describe(&shadowed_child_graph());
            let outcome = renderer
                .render(&texture, &view, WIDTH, HEIGHT)
                .expect("the frame draws");
            assert_eq!(outcome, PresentOutcome::Presented);
        },
        |renderer| renderer.init_gpu(target.clone()),
        "replacing the inline renderer",
    );
}

#[test]
fn a_present_thread_prepared_on_the_same_device_reuses_uploaded_images() {
    let _lock = support::gpu_test_lock();
    let Some(target) = target_or_skip("reuse uploaded images") else {
        return;
    };
    const SIDE: u32 = 1024;
    let image_bytes = (SIDE * SIDE * 4) as u64;
    let pixels = vec![180u8; image_bytes as usize];
    let image = cranpose_ui_graphics::ImageBitmap::from_rgba8(SIDE, SIDE, pixels)
        .expect("large rgba image");
    let graph = support::contract_layer(
        Some(cranpose_core::NodeId(8_801)),
        cranpose_render_common::graph::CachePolicy::None,
        cranpose_ui_graphics::Rect {
            x: 0.0,
            y: 0.0,
            width: WIDTH as f32,
            height: HEIGHT as f32,
        },
        cranpose_render_common::graph::ProjectiveTransform::identity(),
        vec![support::draw_node(
            cranpose_ui_graphics::DrawPrimitive::Image {
                rect: cranpose_ui_graphics::Rect {
                    x: 8.0,
                    y: 8.0,
                    width: 64.0,
                    height: 64.0,
                },
                image,
                alpha: 1.0,
                color_filter: None,
                sampling: cranpose_ui_graphics::ImageSampling::Linear,
                src_rect: None,
            },
            None,
        )],
    );

    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    renderer.init_gpu_compiling_inline_for_tests(target.clone());
    let before_pixels = window_pixels(&mut renderer, &target, &graph);
    let allocated_before = target
        .device
        .generate_allocator_report()
        .map(|report| report.total_allocated_bytes);

    renderer
        .prepare_present_thread(target.clone(), Arc::new(|| {}), None, None)
        .expect("the present thread starts");
    let deadline = Instant::now() + WARM_DEADLINE;
    loop {
        if renderer.warm_next_backend(&image_config()) == NextBackend::Ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the present thread never got warm"
        );
        std::thread::yield_now();
    }
    let allocated_while_both_live = target
        .device
        .generate_allocator_report()
        .map(|report| report.total_allocated_bytes);

    assert_eq!(
        window_pixels(&mut renderer, &target, &graph),
        before_pixels,
        "inline frames keep matching pixels after sharing images with the warming thread"
    );
    if let (Some(before), Some(during)) = (allocated_before, allocated_while_both_live) {
        let growth = during.saturating_sub(before);
        // The warming thread owns its own small targets (128x96 depth/warm image
        // and text atlas) but must not allocate a duplicate 4 MiB copy of the
        // already-uploaded image texture.
        assert!(
            growth < image_bytes,
            "warming a same-device present thread grew allocated GPU memory by {growth} bytes              (>= {image_bytes} byte image); uploaded image textures were duplicated"
        );
    }
}
