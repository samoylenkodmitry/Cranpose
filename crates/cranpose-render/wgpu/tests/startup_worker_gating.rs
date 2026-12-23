use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_render_common::{Renderer, graph::LayerNode};
use cranpose_render_wgpu::{
    CompileHoldGuard, GpuMemoryBudget, GpuTarget, PublishOutcome, TestImages, WgpuRenderer,
    background_compile_threads, optional_device_features, pipelines_created_off_frame,
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, DrawPrimitive, Rect, Stroke};

use crate::{pipeline_cache_lifecycle::CacheFiles, support};

const WIDTH: u32 = 128;
const HEIGHT: u32 = 96;

fn startup_scene() -> LayerNode {
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::draw_node(
                DrawPrimitive::Rect {
                    rect: Rect {
                        x: 8.0,
                        y: 8.0,
                        width: 48.0,
                        height: 48.0,
                    },
                    brush: Brush::solid(Color(0.25, 0.7, 0.45, 1.0)),
                    stroke: None,
                },
                None,
            ),
            support::draw_node(
                DrawPrimitive::RoundRect {
                    rect: Rect {
                        x: 64.0,
                        y: 8.0,
                        width: 48.0,
                        height: 48.0,
                    },
                    brush: Brush::solid(Color(0.2, 0.5, 0.9, 1.0)),
                    radii: CornerRadii::uniform(10.0),
                    stroke: Some(Stroke::new(2.0)),
                },
                None,
            ),
            support::text_node(
                1,
                "Gate",
                Rect {
                    x: 8.0,
                    y: 62.0,
                    width: 80.0,
                    height: 24.0,
                },
                14.0,
            ),
        ],
    )
}

fn target_for_mode(with_pipeline_cache: bool, label: &str) -> Result<GpuTarget, String> {
    let adapter = support::device::headless_adapter(wgpu::Backends::all())?;
    let drop_features = if with_pipeline_cache {
        wgpu::Features::empty()
    } else {
        wgpu::Features::PIPELINE_CACHE
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_features: optional_device_features(&adapter) - drop_features,
        ..Default::default()
    }))
    .map_err(|err| format!("device request failed: {err:?}"))?;
    Ok(GpuTarget::on_adapter(
        &adapter,
        Arc::new(device),
        Arc::new(queue),
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ))
}

fn wait_for_cache_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read(path).is_ok_and(|bytes| !bytes.is_empty()) {
        assert!(
            Instant::now() < deadline,
            "pipeline cache was never written: {}",
            path.display()
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "test polls for a cache file written by the persist watcher"
        )]
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[derive(Clone, Copy)]
enum UnblockTrigger {
    PlaceholderAttach,
    SurfaceLoss,
    HeadlessPacket,
}

fn assert_deferred_until_trigger(
    route_label: &str,
    with_pipeline_cache: bool,
    trigger: UnblockTrigger,
) {
    let Ok(target) = target_for_mode(with_pipeline_cache, route_label) else {
        return;
    };
    if with_pipeline_cache
        && !target
            .device
            .features()
            .contains(wgpu::Features::PIPELINE_CACHE)
    {
        return;
    }

    // The route before this one may leave workers that finish their last job,
    // and the count below takes in every live worker of the process.
    let deadline = Instant::now() + Duration::from_secs(10);
    while background_compile_threads() > 0 {
        assert!(
            Instant::now() < deadline,
            "{route_label}: the workers of the route before must end"
        );
        support::pause(Duration::from_millis(5));
    }
    let off_before = pipelines_created_off_frame();
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    let (wake_tx, _wake_rx) = std::sync::mpsc::channel::<()>();
    renderer
        .init_gpu_threaded(
            target,
            Arc::new(move || {
                let _: Option<()> = wake_tx.send(()).ok();
            }),
            None,
            None,
        )
        .expect("present thread must spawn");

    // Exercise both idle wait on the present thread (would trip an empty-rx
    // starter) and UI-thread background servicing (would trip a premature
    // `pending_background_work` flag).
    support::pause(Duration::from_millis(40));
    let _: usize = renderer.drain_present_returns();
    let _: bool = renderer.needs_frame_warmup();
    renderer.set_memory_budget(GpuMemoryBudget::default());
    support::pause(Duration::from_millis(40));
    let _: usize = renderer.drain_present_returns();

    assert_eq!(
        background_compile_threads(),
        0,
        "{route_label}: startup workers must not spawn before placeholder/surface/packet"
    );
    assert_eq!(
        pipelines_created_off_frame(),
        off_before,
        "{route_label}: zero off-frame pipelines may build before placeholder/surface/packet"
    );

    match trigger {
        UnblockTrigger::PlaceholderAttach => {
            assert!(
                renderer
                    .present_thread()
                    .is_some_and(|thread| thread.attach_offscreen_for_tests(
                        WIDTH,
                        HEIGHT,
                        TestImages::Fresh,
                    )),
                "{route_label}: offscreen attach must present placeholder and ack"
            );
        }
        UnblockTrigger::SurfaceLoss => {
            assert!(
                renderer
                    .present_thread()
                    .expect("threaded present thread")
                    .drop_surface(),
                "{route_label}: drop_surface must reach the present thread"
            );
        }
        UnblockTrigger::HeadlessPacket => {
            renderer.scene_mut().describe(&startup_scene());
            assert_eq!(
                renderer.publish_frame(WIDTH, HEIGHT),
                PublishOutcome::Published,
                "{route_label}: headless packet must publish"
            );
        }
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    while pipelines_created_off_frame() == off_before {
        let _: usize = renderer.drain_present_returns();
        assert!(
            Instant::now() < deadline,
            "{route_label}: deferred startup workers never made progress after trigger"
        );
        support::pause(Duration::from_millis(10));
    }
    support::wait_for_background_compiler_idle();
    renderer.shutdown_present_runtime();
}

// Threaded startup (`StartupWorkers::AfterPlaceholder`) must defer background
// compile workers until after the placeholder clear across all 3 cache routes
// (`Cold`, `Compiled`, `Cached`), while still making progress on surface loss
// and headless packets.
#[test]
fn threaded_startup_workers_defer_until_placeholder_or_progress_across_all_routes() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();

    // 1. Cold route: no cache file yet -> deferred until placeholder attach.
    let _cold_cache = files.select("worker-gating-cold.bin");
    assert_deferred_until_trigger("cold-placeholder", false, UnblockTrigger::PlaceholderAttach);

    // Record a real first-screen cache file for `Compiled` and `Cached` routes.
    let recorded_cache = files.select("worker-gating-recorded.bin");
    {
        let Ok(device) = support::device::HeadlessDevice::request(
            wgpu::Backends::all(),
            wgpu::Limits::default(),
            "worker-gating-record",
        ) else {
            return;
        };
        let mut first = support::LockedRenderer::on_device_compiling_in_background(&device);
        drop(support::capture_graph_settled(
            &mut first,
            &startup_scene(),
            WIDTH,
            HEIGHT,
        ));
        drop(first);
        drop(device);
        wait_for_cache_file(&recorded_cache);
    }

    // 2. Compiled route (same-build records, no `PIPELINE_CACHE`):
    //    deferred until surface loss (`DropSurface`) triggers progress.
    assert_deferred_until_trigger("compiled-surface-loss", false, UnblockTrigger::SurfaceLoss);

    // 3. Cached route (same-build records + `PIPELINE_CACHE`):
    //    deferred until placeholder attach.
    assert_deferred_until_trigger(
        "cached-placeholder",
        true,
        UnblockTrigger::PlaceholderAttach,
    );

    // 4. Cached route with headless packet before surface attach:
    //    deferred until `PresentMsg::Packet` triggers progress.
    assert_deferred_until_trigger(
        "cached-headless-packet",
        true,
        UnblockTrigger::HeadlessPacket,
    );
}

// A first start compiles its two stand-ins, the triangles of shapes and the
// instant pipeline, before any other pipeline. A driver that compiles one
// pipeline at a time then has both ready for the first frame.
#[test]
fn a_first_start_builds_nothing_beside_its_two_stand_ins() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let _cache = files.select("worker-gating-stand-ins.bin");
    let hold = CompileHoldGuard::install();
    // Every frame of an sRGB target needs the output conversion, which a
    // launch builds beside the stand-ins. This target needs none.
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let Ok(renderer) = support::headless_renderer_compiling_in_background_for_beside_locked(format)
    else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while hold.held_builds() < 2 {
        assert!(
            Instant::now() < deadline,
            "both stand-ins must start to build"
        );
        support::pause(Duration::from_millis(5));
    }
    support::pause(Duration::from_millis(100));
    assert_eq!(hold.held_builds(), 2, "a third build started beside them");
    drop(hold);
    drop(renderer);
}
