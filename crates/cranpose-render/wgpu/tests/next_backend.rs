use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_render_common::{Renderer, graph::LayerNode};
use cranpose_render_wgpu::{
    GpuTarget, NextBackend, PresentOutcome, PublishOutcome, TestImages, WgpuRenderer,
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
