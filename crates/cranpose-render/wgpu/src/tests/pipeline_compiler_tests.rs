use std::sync::{Arc, atomic::Ordering, mpsc};

use web_time::{Duration, Instant};

use super::{CompileLane, MOVING_FRAMES_PER_BUILD, PacedLanding, PipelineCompiler};
use crate::present_runtime::PresentStatus;

/// Both lanes run every job off the calling thread. Each starts its jobs in
/// queue order, on several threads, so they may finish in any.
#[test]
fn each_lane_runs_its_jobs_off_the_calling_thread() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    assert!(compiler.is_active());
    let caller = std::thread::current().id();
    for lane in [CompileLane::Demanded, CompileLane::WarmUp] {
        let (finished, observed) = mpsc::channel();
        for index in 0..3 {
            let finished = finished.clone();
            compiler.enqueue(lane, move || {
                finished.send((index, std::thread::current().id())).unwrap();
            });
        }
        let mut indices: Vec<_> = (0..3)
            .map(|_| {
                let (index, thread) = observed.recv_timeout(Duration::from_secs(5)).unwrap();
                assert_ne!(thread, caller);
                index
            })
            .collect();
        indices.sort_unstable();
        assert_eq!(indices, [0, 1, 2]);
    }
}

// Android boosts the threads of the app in front, and a thread takes over the
// priority of its creator, which for a compile thread may be another one. Most
// desktops keep a thread behind once it lowered its priority, so there it does
// not.
#[cfg(any(target_os = "android", target_os = "linux"))]
mod priority {
    use rustix::{
        process::{Pid, getpid, getpriority_process, setpriority_process},
        thread::gettid,
    };

    use super::*;

    fn nice(thread: Option<Pid>) -> i32 {
        getpriority_process(thread).expect("a thread's priority can be read")
    }

    // The priority of a compile for which no frame waits. The system's
    // compositor can run at 0 while the app in front is boosted.
    fn yielding(frames: i32) -> i32 {
        let threads_return = std::thread::spawn(move || {
            setpriority_process(None, frames + 1).expect("a thread may lower its priority");
            setpriority_process(None, frames).is_ok()
        })
        .join()
        .expect("the thread ends");
        if threads_return {
            (frames.max(0) + 10).min(19)
        } else {
            frames
        }
    }

    fn run<T: Send + 'static>(
        compiler: &PipelineCompiler,
        lane: CompileLane,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (sent, received) = mpsc::channel();
        compiler.enqueue(lane, move || {
            assert!(sent.send(job()).is_ok(), "the test waits for the compile");
        });
        received
            .recv_timeout(Duration::from_secs(5))
            .expect("the compile runs")
    }

    #[test]
    fn compiles_yield_the_cpu_to_frames_unless_a_frame_waits_for_them() {
        let (frames, queues) = (nice(Some(getpid())), nice(None));
        let yielding = yielding(frames);
        let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
        for (lane, expected) in [
            (CompileLane::WarmUp, yielding),
            (CompileLane::StandIn, frames),
            (CompileLane::Demanded, yielding),
            (CompileLane::StandIn, frames),
        ] {
            let compiles = run(&compiler, lane, || nice(None));
            assert_eq!(compiles, expected, "{lane:?}");
        }
        assert_eq!(
            nice(None),
            queues,
            "the thread that queues keeps its priority"
        );
    }

    // Runs jobs of `lanes` until the thread `compiles` took one.
    fn run_on(compiler: &PipelineCompiler, compiles: Pid, lanes: &[CompileLane]) {
        let took_one = (0..1000).any(|_| {
            lanes
                .iter()
                .any(|lane| run(compiler, *lane, gettid) == compiles)
        });
        assert!(took_one, "the compile thread takes a job of {lanes:?}");
    }

    #[test]
    fn a_thread_that_the_driver_started_in_a_compile_goes_with_its_compile_thread() {
        let frames = nice(Some(getpid()));
        let yielding = yielding(frames);
        let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
        let (end, ended) = mpsc::channel::<()>();
        let (compiles, driver) = run(&compiler, CompileLane::StandIn, || {
            let (sent, received) = mpsc::channel();
            std::thread::spawn(move || {
                assert!(sent.send(gettid()).is_ok(), "the compile waits");
                assert!(ended.recv().is_err(), "the test ends the thread");
            });
            (gettid(), received.recv().expect("the thread starts"))
        });
        assert_eq!(nice(Some(driver)), frames);
        let no_frame_waits = [CompileLane::Demanded, CompileLane::WarmUp];
        run_on(&compiler, compiles, &no_frame_waits);
        assert_eq!(nice(Some(driver)), yielding, "no frame waits for it");
        run_on(&compiler, compiles, &[CompileLane::StandIn]);
        assert_eq!(nice(Some(driver)), frames, "a frame waits for it again");
        drop(end);
    }
}

#[test]
fn a_demanded_job_runs_while_a_warm_up_is_still_compiling() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let (started, warm_up_started) = mpsc::channel();
    let (release, blocked) = mpsc::channel::<()>();
    compiler.enqueue(CompileLane::WarmUp, move || {
        started.send(()).unwrap();
        blocked.recv().unwrap();
    });
    warm_up_started
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let (ran, demanded_ran) = mpsc::channel();
    compiler.enqueue(CompileLane::Demanded, move || ran.send(()).unwrap());
    assert_eq!(
        demanded_ran.recv_timeout(Duration::from_secs(5)),
        Ok(()),
        "a demanded job must not wait behind a warm-up"
    );
    release.send(()).unwrap();
}

/// Holds every warm-up thread of `compiler` until the returned senders
/// drop, so nothing queued for them lands meanwhile.
pub(crate) fn hold_warm_ups(compiler: &PipelineCompiler) -> Vec<mpsc::Sender<()>> {
    hold(compiler, CompileLane::WarmUp, compiler.warm_up_threads())
}

/// Holds `count` threads of `compiler` inside jobs on `lane` until the
/// returned senders drop.
fn hold(compiler: &PipelineCompiler, lane: CompileLane, count: usize) -> Vec<mpsc::Sender<()>> {
    let (started, holding) = mpsc::channel();
    let releases = (0..count)
        .map(|_| {
            let (release, held) = mpsc::channel::<()>();
            let started = started.clone();
            compiler.enqueue(lane, move || {
                started
                    .send(())
                    .expect("the compiler test channel stays open");
                let _ = held.recv();
            });
            release
        })
        .collect();
    for _ in 0..count {
        holding
            .recv_timeout(Duration::from_secs(5))
            .expect("the compiler test channel stays open");
    }
    releases
}

/// A screen of new materials demands many pipelines at once; once frames
/// stop building their own, the warm-up threads take them while the
/// demanded lane's own thread is busy.
#[test]
fn demanded_jobs_compile_on_idle_warm_up_threads_once_spread() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    compiler.spread_demand(true);
    let threads = 1 + compiler.warm_up_threads();
    let _held = hold(&compiler, CompileLane::Demanded, threads);
}

/// While a frame builds its own pipelines, demanded jobs keep to their one
/// thread, so no more compiles run beside the frame's.
#[test]
fn a_demanded_job_waits_for_its_own_thread_until_spread() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let held = hold(&compiler, CompileLane::Demanded, 1);
    let (ran, demanded_ran) = mpsc::channel();
    compiler.enqueue(CompileLane::Demanded, move || ran.send(()).unwrap());
    assert!(
        demanded_ran
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "idle warm-up threads leave it queued"
    );
    compiler.spread_demand(true);
    assert_eq!(
        demanded_ran.recv_timeout(Duration::from_secs(5)),
        Ok(()),
        "a warm-up thread takes it once spread"
    );
    drop(held);
}

/// A thread that frees up while a warm-up and a demanded job are queued
/// takes the demanded job, though the warm-up was queued first.
#[test]
fn a_warm_up_waits_while_demanded_jobs_are_queued() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    compiler.spread_demand(true);
    let threads = 1 + compiler.warm_up_threads();
    let mut held = hold(&compiler, CompileLane::Demanded, threads);
    let (ran, order) = mpsc::channel();
    let warm_up = ran.clone();
    compiler.enqueue(CompileLane::WarmUp, move || {
        warm_up.send("warm-up").unwrap();
    });
    compiler.enqueue(CompileLane::Demanded, move || ran.send("demanded").unwrap());
    assert!(
        order.recv_timeout(Duration::from_millis(100)).is_err(),
        "every thread is held"
    );
    held.pop();
    assert_eq!(
        order.recv_timeout(Duration::from_secs(5)),
        Ok("demanded"),
        "the one free thread takes the demanded job first"
    );
    drop(held);
    assert_eq!(order.recv_timeout(Duration::from_secs(5)), Ok("warm-up"));
}

// A first screen's stand-ins build side by side, one on each thread.
#[test]
fn stand_ins_take_every_thread() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let threads = 1 + compiler.warm_up_threads();
    let _held = hold(&compiler, CompileLane::StandIn, threads);
}

// No other job starts while a stand-in builds: a driver compiles the jobs
// it is given side by side, and a launch's first frame waits for its
// stand-ins.
#[test]
fn nothing_starts_while_a_stand_in_builds() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    compiler.spread_demand(true);
    let held = hold(&compiler, CompileLane::StandIn, 1);
    let (ran, order) = mpsc::channel();
    let warm_up = ran.clone();
    compiler.enqueue(CompileLane::WarmUp, move || {
        warm_up.send("warm-up").unwrap();
    });
    compiler.enqueue(CompileLane::Demanded, move || ran.send("demanded").unwrap());
    assert!(
        order.recv_timeout(Duration::from_millis(100)).is_err(),
        "both wait for the stand-in"
    );
    drop(held);
    let mut started: Vec<_> = (0..2)
        .map(|_| order.recv_timeout(Duration::from_secs(5)).unwrap())
        .collect();
    started.sort_unstable();
    assert_eq!(started, ["demanded", "warm-up"]);
}

#[test]
fn dropping_every_handle_skips_the_jobs_not_started() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let handle = compiler.clone();
    let (started, observed) = mpsc::channel();
    let threads = compiler.warm_up_threads();
    let releases: Vec<_> = (0..threads)
        .map(|_| {
            let (release, blocked) = mpsc::channel::<()>();
            let started = started.clone();
            compiler.enqueue(CompileLane::WarmUp, move || {
                started.send("blocking").unwrap();
                blocked.recv().unwrap();
            });
            release
        })
        .collect();
    let (ran, second_ran) = mpsc::channel();
    compiler.enqueue(CompileLane::WarmUp, move || ran.send("second").unwrap());
    for _ in 0..threads {
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(5)).unwrap(),
            "blocking"
        );
    }
    drop(compiler);
    assert!(handle.is_active(), "a surviving handle keeps the worker");
    // The last handle waits for the jobs in flight, so they are released
    // while that drop waits.
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        for release in releases {
            release.send(()).expect("a blocking job is waiting");
        }
    });
    drop(handle);
    releaser.join().expect("the releaser ends");
    assert_eq!(
        second_ran.recv_timeout(Duration::from_millis(500)),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "the queued job must be dropped, not run"
    );
}

#[test]
fn an_inactive_compiler_drops_jobs() {
    let compiler = PipelineCompiler::inactive();
    assert!(!compiler.is_active());
    let (ran, observed) = mpsc::channel();
    compiler.enqueue(CompileLane::Demanded, move || ran.send(()).unwrap());
    let deadline = Instant::now() + Duration::from_millis(100);
    assert!(observed.recv_timeout(deadline - Instant::now()).is_err());
}

#[test]
fn the_last_handle_waits_for_the_compile_in_flight() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let (started, compiling) = mpsc::channel();
    let finished = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&finished);
    compiler.enqueue(CompileLane::WarmUp, move || {
        started.send(()).expect("the test is waiting");
        std::thread::sleep(Duration::from_millis(200));
        done.store(true, Ordering::Release);
    });
    compiling
        .recv_timeout(Duration::from_secs(5))
        .expect("the compile starts");

    drop(compiler);

    assert!(
        finished.load(Ordering::Acquire),
        "a dropped compiler must not leave a compile running, which a process exit can crash"
    );
}

/// Runs a job on the demanded lane and returns once it is counted built.
fn build_one(compiler: &PipelineCompiler) {
    let landing = compiler.landing().expect("a spawned compiler");
    let built = landing.built();
    compiler.enqueue(CompileLane::Demanded, || {});
    let deadline = Instant::now() + Duration::from_secs(5);
    while landing.built() == built {
        assert!(Instant::now() < deadline, "the lane runs its jobs");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_pipeline_landing_after_a_placeholder_wakes_the_app_once() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let landing = compiler
        .landing()
        .expect("a spawned compiler reports landings");
    let (woke, wakes) = mpsc::channel();
    landing.wake_with(Box::new(move || {
        let _ = woke.send(());
    }));
    build_one(&compiler);
    assert!(
        wakes.try_recv().is_err(),
        "a landing nothing waits for wakes nothing"
    );
    landing.await_since(landing.built());
    build_one(&compiler);
    assert!(
        wakes.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the awaited landing wakes the app"
    );
    assert!(wakes.try_recv().is_err(), "once");
    assert!(landing.take_landed());
    assert!(!landing.take_landed(), "reading the landing clears it");
}

// The present thread writes its account of a frame after it read the
// landing: a pipeline that lands in between leaves the account saying no
// frame is due, and the landing keeps the next frame due until a frame
// takes it. The app the landing woke must not sleep on the account.
#[test]
fn a_landing_keeps_a_frame_due_over_a_present_account_read_before_it() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let landing = compiler
        .landing()
        .expect("a spawned compiler reports landings");
    let status = PresentStatus::default();
    assert!(status.landing.set(Arc::clone(&landing)).is_ok());
    landing.await_since(landing.built());
    status.needs_frame_warmup.store(false, Ordering::Relaxed);
    assert!(!status.warmup_due(), "nothing has landed yet");
    build_one(&compiler);
    assert!(
        status.warmup_due(),
        "the landing asks for the frame that draws its pipeline"
    );
    assert!(landing.take_landed());
    assert!(
        !status.warmup_due(),
        "the frame that takes the landing ends what it asked"
    );
}

#[test]
fn a_pipeline_landing_before_its_placeholder_is_noted_still_counts() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let landing = compiler
        .landing()
        .expect("a spawned compiler reports landings");
    let frame_start = landing.built();
    build_one(&compiler);
    landing.await_since(frame_start);
    assert!(
        landing.landed(),
        "a pipeline built during the frame that drew the placeholder replaces it next frame"
    );
}

/// Metal compiles in the system's compiler service, so a Metal compiler
/// keeps more warm-ups running side by side than one whose driver compiles
/// in the thread that asks.
#[test]
fn a_metal_compiler_runs_more_warm_ups_side_by_side() {
    let metal = PipelineCompiler::spawn(wgpu::Backend::Metal);
    let vulkan = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    assert!(metal.warm_up_threads() >= 3);
    assert!(metal.warm_up_threads() >= vulkan.warm_up_threads());
    let _held = hold(&metal, CompileLane::WarmUp, metal.warm_up_threads());
}

// The web runs a paced build only after the GPU has done the frame that ran
// the last one, and the next frame's submit is where it learns that: a wait
// nothing ever clears would stop every pipeline after the first.
#[test]
fn a_paced_build_waits_for_the_frame_before_it_and_not_longer() {
    let (_lock, device, queue) = crate::frame_graph::upload_test_device();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Paced landing frame"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let landing = PacedLanding::default();
    assert!(landing.may_build());
    landing.built();
    // The frame that ran the build, submitted and done.
    crate::frame_graph::read_test_texture(&device, &queue, &texture);
    landing.watch(&queue);
    assert!(!landing.may_build());
    // The next frame's submit.
    crate::frame_graph::read_test_texture(&device, &queue, &texture);
    assert!(landing.may_build());
}

// A page that draws no frames runs its paced builds between them, and no
// frame's submit tells when the GPU has done the last: the build's own submit
// and a poll must, or the page would build one pipeline and wait for a frame.
#[test]
fn a_paced_build_between_frames_lands_without_a_frame() {
    let (_lock, device, queue) = crate::frame_graph::upload_test_device();
    let landing = PacedLanding::default();
    landing.built_between_frames(&queue);
    assert!(!landing.may_build());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .expect("the build's submit completes");
    assert!(landing.may_build());
}

// Frames that keep the stand-ins of the frame before submit nothing, and the
// page draws them while it waits for the next landing: the frame that ran
// the build and the frames after it must still tell when the GPU has done
// it, or no build would run again and the stand-ins would stay.
#[test]
fn a_paced_build_lands_over_frames_that_submit_nothing() {
    let (_lock, device, queue) = crate::frame_graph::upload_test_device();
    let landing = PacedLanding::default();
    landing.built();
    landing.watch_unsubmitted(&device, &queue);
    let started = Instant::now();
    while !landing.may_build() && started.elapsed() < Duration::from_secs(5) {
        landing.watch_unsubmitted(&device, &queue);
    }
    assert!(landing.may_build());
}

// A paced build waits for a frame whose scene stands still, and the demo's
// glass tiles tab, whose clock never stops, drew its glass's stand-in for
// good: a demanded build runs after a bounded number of moving frames, and
// moving frames with nothing demanded count nothing toward the next one.
#[test]
fn a_moving_scene_gets_its_demanded_builds_after_a_bounded_wait() {
    let landing = PacedLanding::default();
    for _ in 0..2 * MOVING_FRAMES_PER_BUILD {
        assert!(!landing.waited_out(false));
    }
    for _ in 1..MOVING_FRAMES_PER_BUILD {
        assert!(!landing.waited_out(true));
    }
    assert!(landing.waited_out(true));
    landing.built();
    assert!(!landing.waited_out(true));
}

// Nobody sees the scene of a page that records its first screen move: each
// moving frame lets a demanded build run, and none runs that no draw asks for.
#[test]
fn a_recording_page_gets_its_demanded_builds_while_its_scene_moves() {
    let landing = PacedLanding::default();
    landing.begin_recording();
    for _ in 0..3 {
        assert!(!landing.waited_out(false));
        assert!(landing.waited_out(true));
        landing.built();
    }
}

#[test]
fn single_worker_role_prioritizes_demanded_over_warm_up_without_spread() {
    let mut queues = super::Queues::default();
    let order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let push = |lane: CompileLane, label: &'static str, queues: &mut super::Queues| {
        let log = Arc::clone(&order);
        queues.push(lane, Box::new(move || log.lock().unwrap().push(label)));
    };
    push(CompileLane::WarmUp, "warm", &mut queues);
    push(CompileLane::Demanded, "demanded", &mut queues);
    while let Some(job) = queues.next(super::WorkerRole::Single, false) {
        job();
    }
    assert_eq!(*order.lock().unwrap(), vec!["demanded", "warm"]);
}

#[test]
fn slow_compile_expands_warm_up_workers_to_ceiling() {
    let ceiling = super::worker_pool::INITIAL_WARM_UPS + 2;
    let compiler = PipelineCompiler {
        workers: Some(Arc::new(super::Workers {
            pool: Arc::new(super::Pool::new(ceiling)),
        })),
    };
    assert_eq!(
        compiler.warm_up_threads(),
        super::worker_pool::INITIAL_WARM_UPS
    );

    let (fast_tx, fast_rx) = mpsc::channel();
    compiler.enqueue(CompileLane::WarmUp, move || {
        fast_tx.send(()).unwrap();
    });
    fast_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        compiler.warm_up_threads(),
        super::worker_pool::INITIAL_WARM_UPS
    );

    let (slow_tx, slow_rx) = mpsc::channel();
    let delay = super::worker_pool::SLOW_COMPILE_EXPAND + Duration::from_millis(15);
    compiler.enqueue(CompileLane::WarmUp, move || {
        let (_hold_tx, hold_rx) = mpsc::channel::<()>();
        assert_eq!(
            hold_rx.recv_timeout(delay),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        slow_tx.send(()).unwrap();
    });
    slow_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    while compiler.warm_up_threads() != ceiling && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(compiler.warm_up_threads(), ceiling);
    let _held = hold(&compiler, CompileLane::WarmUp, ceiling);
}

#[test]
fn a_scene_swap_barrier_holds_wakes_and_visible_landings_until_all_deps_complete() {
    let compiler = PipelineCompiler::spawn(wgpu::Backend::Vulkan);
    let landing = compiler
        .landing()
        .expect("a spawned compiler reports landings");
    let (woke, wakes) = mpsc::channel();
    landing.wake_with(Box::new(move || {
        let _sent = woke.send(());
    }));

    let (release_b, wait_b) = mpsc::channel();
    let (started_b, b_running) = mpsc::channel();

    let epoch_a = compiler.enqueue(CompileLane::Demanded, move || {});
    let epoch_b = compiler.enqueue(CompileLane::Demanded, move || {
        let _started = started_b.send(());
        let _released = wait_b.recv_timeout(Duration::from_secs(5));
    });
    assert!(b_running.recv_timeout(Duration::from_secs(5)).is_ok());

    let dep_a = crate::pending_pipelines::PendingPipeline::optional_pending(
        crate::lazy_resource::Pending::new(Arc::new(std::sync::OnceLock::new()), epoch_a),
    );
    let dep_b = crate::pending_pipelines::PendingPipeline::optional_pending(
        crate::lazy_resource::Pending::new(Arc::new(std::sync::OnceLock::new()), epoch_b),
    );
    let since = landing.visible_built();
    landing.await_barrier(
        vec![dep_a, dep_b],
        compiler.live_epoch(),
        since,
        crate::pipeline_compiler::BarrierUpdate::Replace,
    );
    assert!(landing.barrier_active());
    assert_eq!(
        landing.visible_built(),
        since,
        "visible landings must stay frozen while the barrier is active"
    );
    assert!(
        wakes.try_recv().is_err(),
        "partial completion must not wake the host before the full batch finishes"
    );
    assert!(release_b.send(()).is_ok());
    assert!(
        wakes.recv_timeout(Duration::from_secs(5)).is_ok(),
        "draining the final job must release the barrier and wake the host once"
    );
    assert!(!landing.barrier_active());
    assert!(landing.visible_built() > since);
    assert!(landing.take_landed());
    assert!(wakes.try_recv().is_err(), "barrier wakes once");
}
