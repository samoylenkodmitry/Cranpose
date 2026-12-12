// A window the platform takes back while the present thread draws: the
// thread presents nothing more into it, however late it answers, and the
// next surface presents again. The steps of a window's lifecycle wait for
// no frame the thread draws.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_render_common::Renderer;
use cranpose_render_wgpu::{
    CancelReason, FrameHold, PresentOutcome, PresentThread, PublishOutcome, TestImages,
    ThreadAnswer, WgpuRenderer,
};

use crate::present_runtime_contract::{
    HEIGHT, WIDTH, direct_graph, gpu_target, surface_config, threaded_parts,
};

const HELD: Duration = Duration::from_secs(5);

// A renderer on a present thread that draws into a swapchain of three kept
// images, as an Android window's does.
fn threaded_renderer() -> Option<(std::sync::MutexGuard<'static, ()>, WgpuRenderer)> {
    let (lock, mut renderer, target) = match threaded_parts(wgpu::TextureFormat::Bgra8UnormSrgb) {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping: headless WGPU init failed: {err}");
            return None;
        }
    };
    renderer
        .init_gpu_threaded(target, Arc::new(|| {}), None, None)
        .expect("present thread must spawn");
    renderer.scene_mut().describe(&direct_graph());
    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Kept(3)
            )),
        "the thread takes the target"
    );
    Some((lock, renderer))
}

fn outcomes(renderer: &mut WgpuRenderer, count: usize) -> Vec<(u64, PresentOutcome)> {
    let deadline = Instant::now() + HELD;
    let mut outcomes = Vec::new();
    while outcomes.len() < count && Instant::now() < deadline {
        renderer.drain_present_returns_with(&mut |frame_id, outcome, _| {
            outcomes.push((frame_id, outcome));
        });
        std::thread::yield_now();
    }
    outcomes
}

// Publishes a frame the thread holds right after it takes the frame's image.
fn publish_held_frame(renderer: &mut WgpuRenderer) -> FrameHold {
    let hold = renderer
        .present_thread()
        .and_then(PresentThread::hold_next_frame_for_tests)
        .expect("the thread takes the hold");
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published,
        "the thread takes the frame"
    );
    assert!(
        hold.wait_until_held(HELD),
        "the thread takes the frame's image"
    );
    hold
}

fn presented_frames(renderer: &mut WgpuRenderer) -> u64 {
    renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests().1)
        .expect("a threaded renderer has a present thread")
}

#[test]
fn frames_drawing_when_the_window_goes_are_not_presented() {
    let Some((_lock, mut renderer)) = threaded_renderer() else {
        return;
    };
    let hold = publish_held_frame(&mut renderer);
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published,
        "the thread takes the frame"
    );

    let answer = renderer
        .present_thread()
        .map(PresentThread::drop_surface)
        .expect("a threaded renderer has a present thread");
    assert_eq!(
        answer,
        ThreadAnswer::Done,
        "the thread lets the surface go as the window goes"
    );
    drop(hold);

    assert_eq!(
        outcomes(&mut renderer, 2),
        vec![
            (
                1,
                PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable)
            ),
            (
                2,
                PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable)
            ),
        ],
        "neither the frame being drawn nor the one queued behind it reaches the window"
    );
    assert_eq!(
        presented_frames(&mut renderer),
        0,
        "nothing reached the window"
    );

    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published,
        "the thread takes the frame"
    );
    assert_eq!(
        outcomes(&mut renderer, 1),
        vec![(3, PresentOutcome::Cancelled(CancelReason::SurfaceEpoch))],
        "a frame published before the next window comes has no surface to show on"
    );

    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Kept(3)
            )),
        "the thread takes the next window's target"
    );
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published,
        "the thread takes the frame"
    );
    assert_eq!(
        outcomes(&mut renderer, 1),
        vec![(4, PresentOutcome::Presented)],
        "the next window shows its first frame"
    );
    renderer.shutdown_present_runtime();
}

// Runs `step` while the thread holds a frame, which the thread gets back
// once `step` returned or after `HELD`, and says how long `step` took.
fn time_while_held(renderer: &mut WgpuRenderer, step: impl FnOnce(&mut WgpuRenderer)) -> Duration {
    let hold = publish_held_frame(renderer);
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let releaser = std::thread::spawn(move || {
        let _ = wait.recv_timeout(HELD);
        drop(hold);
    });
    let started = Instant::now();
    step(renderer);
    let took = started.elapsed();
    let _ = done.send(());
    releaser.join().expect("the releaser ends");
    took
}

#[test]
fn a_configuration_waits_for_no_frame() {
    let Some((_lock, mut renderer)) = threaded_renderer() else {
        return;
    };
    let took = time_while_held(&mut renderer, |renderer| {
        assert!(
            renderer
                .present_thread()
                .is_some_and(|thread| thread.configure(surface_config(WIDTH, HEIGHT))),
            "the thread takes the configuration"
        );
    });
    assert!(
        took < HELD / 2,
        "configure returned after {took:?}, waiting for the held frame"
    );
    assert_eq!(
        outcomes(&mut renderer, 1),
        vec![(1, PresentOutcome::Presented)],
        "the held frame presents once it is let go"
    );
    renderer.shutdown_present_runtime();
}

#[test]
fn stopping_the_thread_waits_for_no_frame() {
    let Some((_lock, mut renderer)) = threaded_renderer() else {
        return;
    };
    let took = time_while_held(&mut renderer, WgpuRenderer::shutdown_present_runtime);
    assert!(
        took < HELD / 2,
        "the stop returned after {took:?}, waiting for the held frame"
    );
}

#[test]
fn a_new_device_waits_for_no_frame() {
    let Some((_lock, mut renderer)) = threaded_renderer() else {
        return;
    };
    let target = gpu_target(wgpu::TextureFormat::Bgra8UnormSrgb).expect("a second device");
    let took = time_while_held(&mut renderer, |renderer| {
        renderer
            .init_gpu_threaded(target, Arc::new(|| {}), None, None)
            .expect("the new present thread spawns");
    });
    assert!(
        took < HELD / 2,
        "the new device took over after {took:?}, waiting for the held frame"
    );
    renderer.shutdown_present_runtime();
}
