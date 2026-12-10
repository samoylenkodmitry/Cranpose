use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Barrier, MutexGuard,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, NodeId, location_key, rememberMutableStateOf};
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{
    CancelReason, GpuTarget, PresentOutcome, PresentThread, PublishOutcome, TestImages,
    WgpuRenderer, after_first_present, frames_presented,
};
use cranpose_ui::{Box, BoxSpec, Modifier, composable};
use cranpose_ui_graphics::{Color, Rect};

use crate::support;

pub(crate) const WIDTH: u32 = 128;
pub(crate) const HEIGHT: u32 = 96;

fn test_layer(node_id: Option<NodeId>, children: Vec<RenderNode>) -> LayerNode {
    support::contract_layer(
        node_id,
        CachePolicy::None,
        Rect {
            x: 0.0,
            y: 0.0,
            width: WIDTH as f32,
            height: HEIGHT as f32,
        },
        ProjectiveTransform::identity(),
        children,
    )
}

pub(crate) fn direct_graph() -> LayerNode {
    test_layer(
        Some(NodeId(7_700)),
        vec![support::solid_rect(
            Rect {
                x: 16.0,
                y: 12.0,
                width: 64.0,
                height: 48.0,
            },
            Color(0.2, 0.7, 0.3, 1.0),
        )],
    )
}

pub(crate) fn shadowed_child_graph() -> LayerNode {
    let bounds = Rect {
        x: 24.0,
        y: 20.0,
        width: 48.0,
        height: 32.0,
    };
    let mut child = test_layer(
        Some(NodeId(7_701)),
        vec![support::drop_shadow(bounds, Color::BLACK, 6.0)],
    );
    child.size = bounds.size();
    child.layer_bounds = Some(bounds);
    test_layer(
        Some(NodeId(7_702)),
        vec![RenderNode::Layer(Box::new(child))],
    )
}

pub(crate) fn surface_config(width: u32, height: u32) -> wgpu::SurfaceConfiguration {
    wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        color_space: wgpu::SurfaceColorSpace::Auto,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    }
}

pub(crate) fn threaded_parts(
    surface_format: wgpu::TextureFormat,
) -> Result<(MutexGuard<'static, ()>, WgpuRenderer, GpuTarget), String> {
    let lock = support::gpu_test_lock();
    Ok((
        lock,
        WgpuRenderer::new(&[support::TEST_FONT]),
        gpu_target(surface_format)?,
    ))
}

// A target on a device of its own.
pub(crate) fn gpu_target(surface_format: wgpu::TextureFormat) -> Result<GpuTarget, String> {
    let adapter = support::device::headless_adapter(wgpu::Backends::all())?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Present Runtime Contract Test Device"),
        ..Default::default()
    }))
    .map_err(|err| format!("device request failed: {err:?}"))?;
    Ok(GpuTarget::on_adapter(
        &adapter,
        Arc::new(device),
        Arc::new(queue),
        surface_format,
    ))
}

macro_rules! inline_runtime_or_skip {
    ($name:literal) => {{
        match threaded_parts(wgpu::TextureFormat::Bgra8UnormSrgb) {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping {}: headless WGPU init failed: {err}", $name);
                return;
            }
        }
    }};
}

// Publishes the scene at the test size, which the present thread takes.
pub(crate) fn publish(renderer: &mut WgpuRenderer) {
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published,
        "the present thread takes the frame"
    );
}

pub(crate) fn drain_outcomes(renderer: &mut WgpuRenderer) -> Vec<(u64, PresentOutcome)> {
    let mut outcomes = Vec::new();
    renderer.drain_present_returns_with(&mut |frame_id, outcome, _| {
        outcomes.push((frame_id, outcome));
    });
    outcomes
}

#[test]
fn a_surface_never_sits_configured_with_nothing_presented_to_it() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("placeholder frame");
    let mut runtime = renderer.init_gpu_inline_for_tests(target);

    let (_, presented_before, placeholder_before) = renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests())
        .expect("threaded mode must expose the status snapshot");
    assert_eq!(
        (presented_before, placeholder_before),
        (0, 0),
        "nothing has been installed yet"
    );

    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Fresh)
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv()
        .expect("the attach must ack only after the placeholder clear runs");

    let (_, presented_frames, placeholder_frames) = renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests())
        .expect("threaded mode must expose the status snapshot");
    assert_eq!(
        placeholder_frames, 1,
        "installing the surface must fire exactly one placeholder clear,          before the producer could possibly have a real packet ready"
    );
    assert_eq!(
        presented_frames, 0,
        "the placeholder must not be counted as a real content frame"
    );

    renderer.scene_mut().describe(&direct_graph());
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    runtime.pump();
    assert_eq!(renderer.drain_present_returns(), 1);
    let (_, presented_frames, placeholder_frames) = renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests())
        .expect("threaded mode must expose the status snapshot");
    assert_eq!(presented_frames, 1);
    assert_eq!(
        placeholder_frames, 1,
        "a real frame publishing must not fire another placeholder clear"
    );
}

#[test]
fn reconfigure_cancels_waiting_packet_before_ack() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("invalidation-before-ack");
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Fresh)
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv().expect("attach must ack after the pump");
    renderer.scene_mut().describe(&direct_graph());

    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    renderer.note_surface_reconfigured();
    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_reconfigure_unacked_for_tests(surface_config(WIDTH * 2, HEIGHT * 2))
        })
        .expect("inline runtime must accept controls");
    assert!(
        ack.try_recv().is_err(),
        "no ack may fire before the runtime processed the invalidation"
    );

    runtime.pump();
    assert_eq!(
        drain_outcomes(&mut renderer),
        vec![(1, PresentOutcome::Cancelled(CancelReason::SurfaceEpoch))],
        "the waiting packet must cancel for its stale surface epoch"
    );
    ack.try_recv()
        .expect("the ack must have fired — after the cancelled returns were sent");

    assert_eq!(
        renderer.publish_frame(WIDTH * 2, HEIGHT * 2),
        PublishOutcome::Published
    );
    runtime.pump();
    assert_eq!(
        drain_outcomes(&mut renderer),
        vec![(2, PresentOutcome::Presented)],
        "a packet published under the new epoch must render"
    );
}

#[test]
fn drop_surface_cancels_waiting_packet_with_buffers_returned() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("drop-surface cancel");
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Fresh)
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv().expect("attach must ack after the pump");
    renderer.scene_mut().describe(&direct_graph());

    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );

    renderer.note_surface_reconfigured();
    let ack = renderer
        .present_thread()
        .and_then(PresentThread::send_drop_surface_unacked_for_tests)
        .expect("inline runtime must accept controls");
    runtime.pump();
    assert_eq!(
        drain_outcomes(&mut renderer),
        vec![(
            1,
            PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable)
        )],
        "a packet waiting when the surface died cancels as SurfaceUnavailable"
    );
    ack.try_recv().expect("drop must ack after the cancel");

    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    runtime.pump();
    assert_eq!(
        drain_outcomes(&mut renderer),
        vec![(2, PresentOutcome::Cancelled(CancelReason::SurfaceEpoch))],
        "after the drop the producer's epoch is ahead of the runtime's \
         (DropSurface carries none), so the next packet cancels for it"
    );
}

#[test]
fn needs_frame_warmup_reads_present_thread_atomic() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("warmup atomic");
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Fresh)
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv().expect("attach must ack after the pump");

    assert!(
        !renderer.needs_frame_warmup(),
        "before any frame the snapshot must read false"
    );

    renderer.scene_mut().describe(&shadowed_child_graph());
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    runtime.pump();
    assert_eq!(renderer.drain_present_returns(), 1);

    // The shadow waits for its blur, or misses the shadow cache when the
    // blur was built: either asks for another frame, the first from the
    // compiling thread once the blur lands.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !renderer.needs_frame_warmup() {
        assert!(
            Instant::now() < deadline,
            "the shadow's first frame must ask for the frame after it"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let (atomic_warmup, _, _) = renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests())
        .expect("threaded mode must expose the status snapshot");
    assert!(atomic_warmup);
    assert_eq!(
        renderer.needs_frame_warmup(),
        atomic_warmup,
        "the producer trait read must be exactly the atomic"
    );

    // Frames ask for the next one until the pipelines they drew stand-ins
    // for have landed and the shadow cache stops missing.
    let deadline = Instant::now() + Duration::from_secs(30);
    while (renderer.needs_frame_warmup()
        || renderer.awaits_pipelines()
        || renderer.frame_warmup_due_in().is_some())
        && Instant::now() < deadline
    {
        if renderer.needs_frame_warmup() {
            assert_eq!(
                renderer.publish_frame(WIDTH, HEIGHT),
                PublishOutcome::Published
            );
            runtime.pump();
            assert_eq!(renderer.drain_present_returns(), 1);
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let (atomic_warmup, _, _) = renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests())
        .expect("threaded mode must expose the status snapshot");
    assert_eq!(renderer.needs_frame_warmup(), atomic_warmup);
    assert!(
        !atomic_warmup,
        "warmup must settle once the shadow cache stops missing"
    );
}

#[test]
fn real_thread_runtime_smoke() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("real-thread smoke");
    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
    renderer
        .init_gpu_threaded(
            target,
            Arc::new(move || {
                let _ = wake_tx.send(());
            }),
            None,
            None,
        )
        .expect("present thread must spawn");
    renderer.scene_mut().describe(&direct_graph());

    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    wake_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the present thread must wake the producer after returns");
    let outcomes = drain_with_timeout(&mut renderer, 1);
    assert_eq!(
        outcomes,
        vec![(
            1,
            PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable)
        )],
        "a surfaceless runtime must refuse the packet, not drop it"
    );
    assert_eq!(
        renderer.present_thread_id().is_some(),
        cfg!(any(target_os = "linux", target_os = "android")),
        "a started present thread names itself where scheduler hints take thread ids"
    );

    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.reconfigure(surface_config(WIDTH, HEIGHT))),
        "reconfigure must be acknowledged"
    );
    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Fresh
            )),
        "offscreen attach must be acknowledged"
    );
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    let outcomes = drain_with_timeout(&mut renderer, 1);
    assert_eq!(
        outcomes,
        vec![(2, PresentOutcome::Presented)],
        "the real present thread must render against the offscreen target"
    );
    let (_, presented_frames, _) = renderer
        .present_thread()
        .map(|thread| thread.status_snapshot_for_tests())
        .expect("threaded mode must expose the status snapshot");
    assert_eq!(presented_frames, 1);

    renderer.shutdown_present_runtime();
    assert!(
        !renderer.needs_frame_warmup(),
        "after shutdown the renderer reads as uninitialized"
    );
    assert_eq!(renderer.present_thread_id(), None);
}

/// Counts the presents it sees, and says when the runtime lets it go.
struct CountingObserver {
    presents: Arc<AtomicUsize>,
    dropped: std::sync::mpsc::Sender<()>,
}

impl cranpose_render_wgpu::PresentObserver for CountingObserver {
    fn before_present(&mut self, _surface: &wgpu::Surface<'static>) {
        self.presents.fetch_add(1, Ordering::Relaxed);
    }

    fn after_present(&mut self, _surface: &wgpu::Surface<'static>) {}
}

impl Drop for CountingObserver {
    fn drop(&mut self) {
        let _ = self.dropped.send(());
    }
}

#[test]
fn a_present_observer_sees_only_surface_presents_and_leaves_with_the_runtime() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("present observer");
    let presents = Arc::new(AtomicUsize::new(0));
    let (dropped_tx, dropped_rx) = std::sync::mpsc::channel::<()>();
    renderer
        .init_gpu_threaded(
            target,
            Arc::new(|| {}),
            None,
            Some(Box::new(CountingObserver {
                presents: Arc::clone(&presents),
                dropped: dropped_tx,
            })),
        )
        .expect("present thread must spawn");
    renderer.scene_mut().describe(&direct_graph());
    assert!(
        renderer
            .present_thread()
            .is_some_and(|thread| thread.attach_offscreen_for_tests(
                WIDTH,
                HEIGHT,
                TestImages::Fresh
            ))
    );
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    assert_eq!(
        drain_with_timeout(&mut renderer, 1),
        vec![(1, PresentOutcome::Presented)]
    );
    assert_eq!(
        presents.load(Ordering::Relaxed),
        0,
        "a frame drawn off screen is no present for the platform to watch"
    );
    renderer.shutdown_present_runtime();
    dropped_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("shutting the runtime down must release its observer");
}

fn drain_with_timeout(renderer: &mut WgpuRenderer, count: usize) -> Vec<(u64, PresentOutcome)> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut outcomes = Vec::new();
    while outcomes.len() < count && Instant::now() < deadline {
        renderer.drain_present_returns_with(&mut |frame_id, outcome, _| {
            outcomes.push((frame_id, outcome));
        });
        if outcomes.len() < count {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    outcomes
}

#[test]
fn queued_packets_keep_complete_pixels_while_the_producer_changes_the_scene() {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (_lock, mut producer, target) =
        threaded_parts(format).expect("queued packet guard requires a GPU adapter");
    // Both renderers compile each pipeline where first needed: a frame drawn
    // while a pipeline compiles in the background carries stand-in draws,
    // which neither the expected pixels nor the packet compared with them
    // may hold.
    producer.init_gpu_compiling_inline_for_tests(target.clone());
    let (packets, incoming) =
        std::sync::mpsc::sync_channel::<(cranpose_render_wgpu::HeldFramePacket, Vec<u8>)>(2);
    let (start, ready) = std::sync::mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let mut consumer = WgpuRenderer::new(&[support::TEST_FONT]);
            consumer.init_gpu_compiling_inline_for_tests(target.clone());
            let (device, queue) = (&target.device, &target.queue);
            let (texture, view) = support::render_target(
                device,
                WIDTH,
                HEIGHT,
                format,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            );
            ready.recv().expect("producer queued two frames");
            let mut rendered = 0;
            for (packet, expected) in incoming {
                assert_eq!(
                    consumer
                        .render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, packet)
                        .expect("consumer render"),
                    PresentOutcome::Presented,
                );
                let pixels = support::read_texture(device, queue, &texture);
                support::assert_same_bytes(
                    &format!("concurrent packet {rendered}"),
                    WIDTH,
                    &pixels,
                    &expected,
                );
                rendered += 1;
            }
            assert_eq!(rendered, 12);
            assert_eq!(consumer.device_error_count_for_tests(), 0);
        });
        for index in 0..12 {
            let color = if index % 2 == 0 {
                Color::RED
            } else {
                Color::BLUE
            };
            producer.scene_mut().describe(&test_layer(
                Some(NodeId(7_703)),
                vec![
                    support::solid_rect(
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width: WIDTH as f32,
                            height: HEIGHT as f32,
                        },
                        Color::BLACK,
                    ),
                    support::solid_rect(
                        Rect {
                            x: 8.0 + index as f32 * 5.0,
                            y: 12.0,
                            width: 40.0,
                            height: 60.0,
                        },
                        color,
                    ),
                ],
            ));
            let expected = producer.capture_frame(WIDTH, HEIGHT).expect("serial frame");
            assert!(expected.pixels.as_chunks::<4>().0.iter().any(|pixel| {
                if index % 2 == 0 {
                    pixel[0] > 240 && pixel[2] < 10
                } else {
                    pixel[2] > 240 && pixel[0] < 10
                }
            }));
            let packet = producer
                .build_frame_packet_for_tests(WIDTH, HEIGHT)
                .expect("producer packet");
            packets
                .send((packet, expected.pixels))
                .expect("packet send");
            if index == 1 {
                start.send(()).expect("consumer ready");
            }
        }
        drop(packets);
        drop(start);
        worker.join().expect("consumer thread");
    });
}

#[test]
fn a_lost_device_refuses_frames() {
    let (_lock, mut renderer, target) = inline_runtime_or_skip!("device loss");
    let lost = Arc::clone(&target.device);
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Fresh)
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv().expect("the offscreen target is attached");
    renderer.scene_mut().describe(&direct_graph());

    lost.destroy();
    if let Err(error) = lost.poll(wgpu::PollType::wait_indefinitely()) {
        eprintln!("the lost device polled: {error}");
    }
    assert_eq!(
        renderer.publish_frame(WIDTH, HEIGHT),
        PublishOutcome::Published
    );
    runtime.pump();
    assert_eq!(
        drain_outcomes(&mut renderer),
        vec![(1, PresentOutcome::Cancelled(CancelReason::DeviceLost))],
        "a frame after the loss is refused, not encoded on the lost device"
    );
}

// Where the spot of each step sits: elsewhere each step, as the cursor of
// the still wall.
const SPOTS: [[f32; 4]; 5] = [
    [8.0, 8.0, 8.0, 8.0],
    [100.0, 10.0, 8.0, 8.0],
    [20.0, 70.0, 8.0, 8.0],
    [90.0, 60.0, 8.0, 8.0],
    [56.0, 40.0, 8.0, 8.0],
];

// A dark page with a light spot that sits elsewhere at each `step`.
#[composable]
fn MovingSpot(step: MutableState<u32>) {
    Box(
        Modifier::empty().fill_max_size().background(Color::BLACK),
        BoxSpec::default(),
        move || {
            let spot = SPOTS[step.value() as usize % SPOTS.len()];
            Box(
                support::rect_modifier(spot).background(Color::WHITE),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

// A window starts on a surface whose images keep what they presented, two
// frames in flight. Each image the surface has not handed out yet holds no
// frame: the producer collects the whole page until every image took a
// frame, so the present thread refuses no frame.
#[test]
fn a_new_surface_refuses_no_frame() {
    let Ok((_lock, mut renderer, target)) = threaded_parts(wgpu::TextureFormat::Rgba8Unorm) else {
        eprintln!("skipping kept images: headless WGPU init failed");
        return;
    };
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let attach = |shell: &mut AppShell<WgpuRenderer>, images| {
        shell
            .renderer()
            .present_thread()
            .and_then(|thread| {
                thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, images)
            })
            .expect("inline runtime must accept controls")
    };
    let step: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&step);
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        move || {
            let state = rememberMutableStateOf(|| 0u32);
            *slot.borrow_mut() = Some(state);
            MovingSpot(state);
        }
    });
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.update();
    let state = step.borrow().expect("the page remembers its step");
    let mut frame = 0;
    let mut next_frame = |shell: &mut AppShell<WgpuRenderer>| {
        frame += 1;
        shell.debug_enter_app_context(|| state.set(frame));
        shell.update();
        shell.renderer().publish_frame(WIDTH, HEIGHT)
    };

    // The pipelines of whole and of partial frames land first, and the
    // frames come to draw only the part of the window they change, as a
    // window's frames do once it runs: a frame that draws a stand-in leaves
    // its image holding no frame, and frames that draw whole skip working
    // out their damage for a while.
    let ack = attach(&mut shell, TestImages::Kept(3));
    runtime.pump();
    ack.try_recv().expect("the warm-up swapchain is attached");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut settled = 0;
    while settled < 6 && Instant::now() < deadline {
        assert_eq!(next_frame(&mut shell), PublishOutcome::Published);
        runtime.pump();
        drain_outcomes(shell.renderer());
        let part = shell.renderer().last_frame_stats().is_some_and(|stats| {
            stats.placeholder_draws + stats.shape_pipeline_fallback_draws + stats.instant_draws == 0
                && stats.repainted_pixels < u64::from(WIDTH * HEIGHT)
        });
        settled = if part && !shell.renderer().awaits_pipelines() {
            settled + 1
        } else {
            0
        };
    }
    assert_eq!(settled, 6, "the warm-up frames come to draw a part");

    // A new surface of four images, two frames in flight as on a window: the
    // thread draws a frame only once the next is published, so the producer
    // collects each frame before the frame before it comes back.
    let ack = attach(&mut shell, TestImages::Kept(4));
    runtime.pump();
    ack.try_recv().expect("the test swapchain is attached");
    let mut outcomes = Vec::new();
    for _ in 0..24 {
        assert_eq!(next_frame(&mut shell), PublishOutcome::Published);
        runtime.step_one_message();
        outcomes.extend(drain_outcomes(shell.renderer()));
    }
    runtime.consume_waiting();
    outcomes.extend(drain_outcomes(shell.renderer()));

    assert!(
        outcomes
            .iter()
            .all(|(_, outcome)| *outcome == PresentOutcome::Presented),
        "every frame of the new surface draws: {outcomes:?}"
    );
}

// An app reads `frames_presented` to tell when its first frame is on the
// screen: a frame drawn into a texture of its own is none, each frame the
// present thread hands to the swapchain is one.
#[test]
fn only_frames_handed_to_a_swapchain_count_as_presented() {
    {
        let Ok(mut renderer) = support::headless_renderer() else {
            eprintln!("skipping presented frames: headless WGPU init failed");
            return;
        };
        let graph = support::page_graph(
            16,
            16,
            vec![support::solid_rect(
                Rect {
                    x: 2.0,
                    y: 2.0,
                    width: 12.0,
                    height: 12.0,
                },
                Color::WHITE,
            )],
        );
        let before = frames_presented();
        support::capture_graph(&mut renderer, &graph, 16, 16);
        assert_eq!(
            frames_presented(),
            before,
            "a frame drawn into a texture is no present"
        );
    }

    let Ok((_lock, mut renderer, target)) = threaded_parts(wgpu::TextureFormat::Rgba8Unorm) else {
        eprintln!("skipping presented frames: headless WGPU init failed");
        return;
    };
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let step: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&step);
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        move || {
            let state = rememberMutableStateOf(|| 0u32);
            *slot.borrow_mut() = Some(state);
            MovingSpot(state);
        }
    });
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.update();
    let state = step.borrow().expect("the page remembers its step");
    let ack = shell
        .renderer()
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Kept(3))
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv().expect("the test swapchain is attached");

    let before = frames_presented();
    let mut outcomes = Vec::new();
    for frame in 1..=6 {
        shell.debug_enter_app_context(|| state.set(frame));
        shell.update();
        assert_eq!(
            shell.renderer().publish_frame(WIDTH, HEIGHT),
            PublishOutcome::Published
        );
        runtime.step_one_message();
        outcomes.extend(drain_outcomes(shell.renderer()));
    }
    runtime.consume_waiting();
    outcomes.extend(drain_outcomes(shell.renderer()));
    let presented = outcomes
        .iter()
        .filter(|(_, outcome)| *outcome == PresentOutcome::Presented)
        .count() as u64;
    assert!(presented > 0, "the swapchain took frames: {outcomes:?}");
    assert_eq!(
        frames_presented() - before,
        presented,
        "each frame handed to the swapchain counts once: {outcomes:?}"
    );
}

// A launch logs its first frame with `after_first_present`: the present
// thread runs what waits right after it hands the first frame to the
// swapchain, with that present counted, and no later frame has to come.
// What waits once a frame was presented runs at once.
#[test]
fn what_waits_for_the_first_present_runs_right_after_it() {
    if support::run_isolated_test(
        "present_runtime_contract::what_waits_for_the_first_present_runs_right_after_it",
    ) {
        return;
    }
    let Ok((_lock, mut renderer, target)) = threaded_parts(wgpu::TextureFormat::Rgba8Unorm) else {
        eprintln!("skipping the first present: headless WGPU init failed");
        return;
    };
    assert_eq!(frames_presented(), 0, "the process presented nothing yet");
    let seen = Arc::new(AtomicU64::new(u64::MAX));
    let runs = Arc::new(AtomicUsize::new(0));
    {
        let (seen, runs) = (Arc::clone(&seen), Arc::clone(&runs));
        after_first_present(move || {
            seen.store(frames_presented(), Ordering::SeqCst);
            runs.fetch_add(1, Ordering::SeqCst);
        });
    }
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), || {
        let state = rememberMutableStateOf(|| 1u32);
        MovingSpot(state);
    });
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.update();
    let ack = shell
        .renderer()
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Kept(3))
        })
        .expect("inline runtime must accept controls");
    runtime.pump();
    ack.try_recv().expect("the test swapchain is attached");
    // The first frames may go to the swapchain's kept images; each step
    // checks that what waits ran exactly when the first present counted.
    for _ in 0..6 {
        assert_eq!(
            shell.renderer().publish_frame(WIDTH, HEIGHT),
            PublishOutcome::Published
        );
        runtime.step_one_message();
        let _: usize = shell.renderer().drain_present_returns();
        let expected = if frames_presented() == 0 {
            (0, u64::MAX)
        } else {
            (1, 1)
        };
        assert_eq!(
            (runs.load(Ordering::SeqCst), seen.load(Ordering::SeqCst)),
            expected,
            "the first present runs what waited once, right after it counted"
        );
        shell.update();
    }
    assert!(frames_presented() > 0, "the swapchain took a frame");
    let late = Arc::new(AtomicUsize::new(0));
    {
        let late = Arc::clone(&late);
        after_first_present(move || {
            late.fetch_add(1, Ordering::SeqCst);
        });
    }
    assert_eq!(
        late.load(Ordering::SeqCst),
        1,
        "what waits once a frame was presented runs at once"
    );
}

#[test]
fn concurrent_renderers_sharing_one_device_both_receive_device_loss() {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (_lock, mut first, target) =
        threaded_parts(format).expect("concurrent device sentry test requires a GPU adapter");
    let first_lost = Arc::new(AtomicUsize::new(0));
    let second_lost = Arc::new(AtomicUsize::new(0));
    let first_flag = Arc::clone(&first_lost);
    first.set_device_lost_handler(Arc::new(move || {
        first_flag.fetch_add(1, Ordering::SeqCst);
    }));
    let second_flag = Arc::clone(&second_lost);
    let start = Barrier::new(2);
    let ready = Barrier::new(2);
    let done = Barrier::new(2);
    let target_for_second = target.clone();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut second = WgpuRenderer::new(&[support::TEST_FONT]);
            second.set_device_lost_handler(Arc::new(move || {
                second_flag.fetch_add(1, Ordering::SeqCst);
            }));
            start.wait();
            second.init_gpu_compiling_inline_for_tests(target_for_second);
            ready.wait();
            done.wait();
            drop(second);
        });
        start.wait();
        first.init_gpu_compiling_inline_for_tests(target.clone());
        ready.wait();
        target.device.destroy();
        drop(target.device.poll(wgpu::PollType::wait_indefinitely()));
        done.wait();
        worker.join().expect("second renderer thread");
    });
    drop(first);

    assert_eq!(
        first_lost.load(Ordering::SeqCst),
        1,
        "first renderer must still receive device loss when a second renderer initializes concurrently"
    );
    assert_eq!(
        second_lost.load(Ordering::SeqCst),
        1,
        "second renderer must also receive device loss on the shared device"
    );
}

#[test]
fn concurrent_renderer_using_device_during_initialization_hits_installed_error_handler() {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (_lock, mut first, target) =
        threaded_parts(format).expect("concurrent device sentry test requires a GPU adapter");
    let start = Barrier::new(2);
    let target_for_second = target.clone();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut second = WgpuRenderer::new(&[support::TEST_FONT]);
            start.wait();
            second.init_gpu_compiling_inline_for_tests(target_for_second.clone());
            // Immediately trigger an uncaptured validation error on the shared
            // device. Without waiting for callback installation to finish,
            // wgpu's default handler would panic here.
            drop(
                target_for_second
                    .device
                    .create_buffer(&wgpu::BufferDescriptor {
                        label: Some("sentry-init-validation-probe-second"),
                        size: u64::MAX - 3,
                        usage: wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
            );
            drop(second);
        });
        start.wait();
        first.init_gpu_compiling_inline_for_tests(target.clone());
        drop(target.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sentry-init-validation-probe-first"),
            size: u64::MAX - 3,
            usage: wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        worker.join().expect("second renderer thread");
    });
    drop(target.device.poll(wgpu::PollType::wait_indefinitely()));
    drop(first);
}
