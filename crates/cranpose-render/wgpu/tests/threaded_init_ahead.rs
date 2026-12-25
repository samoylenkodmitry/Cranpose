use std::{
    sync::{Arc, mpsc::channel},
    time::{Duration, Instant},
};

use cranpose_render_common::Renderer;
use cranpose_render_wgpu::{
    PresentOutcome, PresentThread, TestImages, WgpuRenderer, pipelines_created_off_frame,
};

use crate::{
    present_runtime_contract::{HEIGHT, WIDTH, direct_graph, publish, threaded_parts},
    support,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

fn wait_until(what: &str, mut holds: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !holds() {
        assert!(Instant::now() < deadline, "{what}");
        support::pause(Duration::from_millis(5));
    }
}

fn assert_frame_is_presented(renderer: &mut WgpuRenderer) {
    let mut returned = None;
    wait_until("the frame must come back", || {
        renderer.drain_present_returns_with(&mut |_, outcome, _| returned = Some(outcome));
        returned.is_some()
    });
    assert_eq!(
        returned,
        Some(PresentOutcome::Presented),
        "the frame must reach the surface"
    );
    support::wait_for_background_compiler_idle();
    renderer.shutdown_present_runtime();
}

#[test]
fn a_frame_published_while_the_device_opens_draws_once_it_is_open() {
    let (_lock, mut renderer, target) =
        threaded_parts(FORMAT).expect("the test needs a GPU adapter");
    let (open, opened) = channel::<()>();
    renderer
        .init_gpu_threaded_ahead(
            move || opened.recv().ok().map(|()| (target, None)),
            Arc::new(|| {}),
            None,
        )
        .expect("the present thread must start");
    renderer.scene_mut().describe(&direct_graph());
    let attached = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Fresh)
        })
        .expect("a thread without a device yet must take the surface");
    publish(&mut renderer);
    assert!(
        attached.recv_timeout(Duration::from_millis(40)).is_err(),
        "nothing draws without a device"
    );

    open.send(()).expect("the thread waits for the device");
    assert_frame_is_presented(&mut renderer);
}

#[test]
fn the_first_pipelines_compile_before_the_surface_comes() {
    let (_lock, mut renderer, target) =
        threaded_parts(FORMAT).expect("the test needs a GPU adapter");
    let before = pipelines_created_off_frame();
    renderer
        .init_gpu_threaded_ahead(move || Some((target, None)), Arc::new(|| {}), None)
        .expect("the present thread must start");
    wait_until("the first pipelines must compile", || {
        pipelines_created_off_frame() > before
    });
    support::wait_for_background_compiler_idle();
    renderer.shutdown_present_runtime();
}

#[test]
fn a_renderer_whose_device_does_not_open_starts_again_on_another() {
    let (_lock, mut renderer, target) =
        threaded_parts(FORMAT).expect("the test needs a GPU adapter");
    renderer
        .init_gpu_threaded_ahead(|| None, Arc::new(|| {}), None)
        .expect("the present thread must start");
    renderer.scene_mut().describe(&direct_graph());
    wait_until("a thread without a device must end", || {
        !renderer
            .present_thread()
            .is_some_and(PresentThread::drop_surface)
    });

    renderer
        .init_gpu_threaded(target, Arc::new(|| {}), None, None)
        .expect("the present thread must start");
    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Fresh
            )),
        "the thread must take the surface"
    );
    publish(&mut renderer);
    assert_frame_is_presented(&mut renderer);
}
