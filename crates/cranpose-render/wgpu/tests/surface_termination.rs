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

// Runs `step`, which `what` names, while the thread holds a frame, and
// fails unless `step` returns before the frame is let go: a helper lets it
// go once `step` returned, or after `HELD` for a step that waits for it.
fn assert_waits_for_no_frame(
    renderer: &mut WgpuRenderer,
    what: &str,
    step: impl FnOnce(&mut WgpuRenderer),
) {
    let hold = publish_held_frame(renderer);
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let releaser = std::thread::spawn(move || {
        let heard = wait.recv_timeout(HELD).is_ok();
        drop(hold);
        heard
    });
    let started = Instant::now();
    step(renderer);
    let took = started.elapsed();
    let releaser_waited = done.send(()).is_ok();
    let releaser_heard = releaser.join().expect("the releaser ends");
    assert!(
        releaser_waited && releaser_heard,
        "{what} returned after {took:?}, once the held frame was let go"
    );
}

#[test]
fn a_configuration_waits_for_no_frame() {
    let Some((_lock, mut renderer)) = threaded_renderer() else {
        return;
    };
    assert_waits_for_no_frame(&mut renderer, "configure", |renderer| {
        assert!(
            renderer
                .present_thread()
                .is_some_and(|thread| thread.configure(surface_config(WIDTH, HEIGHT))),
            "the thread takes the configuration"
        );
    });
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
    assert_waits_for_no_frame(
        &mut renderer,
        "the stop",
        WgpuRenderer::shutdown_present_runtime,
    );
}

#[test]
fn a_new_device_waits_for_no_frame() {
    let Some((_lock, mut renderer)) = threaded_renderer() else {
        return;
    };
    let target = gpu_target(wgpu::TextureFormat::Bgra8UnormSrgb).expect("a second device");
    assert_waits_for_no_frame(&mut renderer, "the new device", |renderer| {
        renderer
            .init_gpu_threaded(target, Arc::new(|| {}), None, None)
            .expect("the new present thread spawns");
    });
    renderer.shutdown_present_runtime();
}
