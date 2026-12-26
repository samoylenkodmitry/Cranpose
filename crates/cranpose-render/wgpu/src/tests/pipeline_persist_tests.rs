use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use web_time::{Duration, Instant};

use super::{
    CHANGES, CompileActivity, PersistSignal, PipelineRecords, Recorded, ShaderPipelineRecord,
    WaitWindows, Wake, merge_records, note_change,
};
use crate::pipeline_compiler::{note_jobs_queued, note_jobs_skipped};

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct InFlightGuard(usize);

impl InFlightGuard {
    fn new(count: usize) -> Self {
        note_jobs_queued(count);
        Self(count)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        note_jobs_skipped(self.0);
    }
}

#[test]
fn wait_uses_warmup_checkpoint_while_compiles_run_and_shortens_when_idle() {
    // Other tests of the process compile pipelines meanwhile.
    static COMPILES: AtomicBool = AtomicBool::new(true);
    static SIGNAL: PersistSignal = PersistSignal::new(|| {
        if COMPILES.load(Ordering::Acquire) {
            CompileActivity::Active
        } else {
            CompileActivity::Idle
        }
    });
    let written = SIGNAL.revision();
    let stopped = Arc::new(AtomicBool::new(false));
    let waiter_stopped = Arc::clone(&stopped);
    let windows = WaitWindows {
        quiet: Duration::from_millis(30),
        checkpoint: Duration::from_millis(600),
    };
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        tx.send(SIGNAL.wait_for_quiet(written, windows, &waiter_stopped))
            .expect("send wake");
    });

    SIGNAL.lock().revision += 1;
    SIGNAL.wake();
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(90)),
        Err(mpsc::RecvTimeoutError::Timeout),
        "active warm-up must not flush on the short idle quiet window"
    );

    COMPILES.store(false, Ordering::Release);
    SIGNAL.wake();
    let wake = rx
        .recv_timeout(Duration::from_millis(450))
        .expect("draining warm-up must switch back to the short quiet window immediately");
    handle.join().expect("waiter thread");
    assert!(matches!(wake, Wake::Quiet(rev) if rev > written));
}

#[test]
fn wait_stops_immediately_during_active_warmup() {
    let _guard = TEST_LOCK.lock().expect("persist test lock");
    let _in_flight = InFlightGuard::new(1);
    let written = CHANGES.revision();
    let stopped = Arc::new(AtomicBool::new(false));
    let waiter_stopped = Arc::clone(&stopped);
    let windows = WaitWindows {
        quiet: Duration::from_millis(30),
        checkpoint: Duration::from_secs(5),
    };
    let started = Instant::now();
    let handle = thread::spawn(move || CHANGES.wait_for_quiet(written, windows, &waiter_stopped));

    note_change();
    CHANGES.stop(&stopped);
    let wake = handle.join().expect("waiter thread");
    assert!(matches!(wake, Wake::Stopped(rev) if rev > written));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn wait_flushes_on_warmup_checkpoint_during_sustained_compiles() {
    let _guard = TEST_LOCK.lock().expect("persist test lock");
    let _in_flight = InFlightGuard::new(1);
    let written = CHANGES.revision();
    let stopped = Arc::new(AtomicBool::new(false));
    let waiter_stopped = Arc::clone(&stopped);
    let windows = WaitWindows {
        quiet: Duration::from_millis(30),
        checkpoint: Duration::from_millis(400),
    };
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let handle = thread::spawn(move || {
        tx.send(CHANGES.wait_for_quiet(written, windows, &waiter_stopped))
            .expect("send wake");
    });

    note_change();
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(80)),
        Err(mpsc::RecvTimeoutError::Timeout),
        "sustained warm-up must wait until the checkpoint window before flushing"
    );
    note_change();
    let wake = rx
        .recv_timeout(Duration::from_millis(2000))
        .expect("sustained warm-up must flush at the bounded checkpoint");
    handle.join().expect("waiter thread");
    assert!(
        matches!(wake, Wake::Quiet(rev) if rev >= written + 2),
        "checkpoint wake must carry both revisions"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(350),
        "checkpoint flush must not fire early"
    );
}

#[test]
fn merge_records_keeps_sibling_entries_without_promoting_old_build_shaders() {
    let old_shader = ShaderPipelineRecord {
        source: 1,
        overrides: 2,
        constants: vec![("A".to_string(), 1.0)],
    };
    let fresh_shader = ShaderPipelineRecord {
        source: 3,
        overrides: 4,
        constants: vec![("B".to_string(), 2.0)],
    };
    let base = PipelineRecords {
        shapes: vec![
            Recorded {
                entry: 10,
                age: 2,
                first_screen: true,
            },
            Recorded {
                entry: 20,
                age: 0,
                first_screen: false,
            },
        ],
        shaders: vec![Recorded {
            entry: old_shader.clone(),
            age: 0,
            first_screen: false,
        }],
        fixed: vec![Recorded {
            entry: "glyph".to_string(),
            age: 0,
            first_screen: false,
        }],
        draw_costs: Vec::new(),
        from_other_build: false,
    };
    let on_disk = PipelineRecords {
        shapes: vec![Recorded {
            entry: 10,
            age: 0,
            first_screen: false,
        }],
        shaders: vec![Recorded {
            entry: fresh_shader.clone(),
            age: 0,
            first_screen: true,
        }],
        fixed: vec![Recorded {
            entry: "image".to_string(),
            age: 0,
            first_screen: true,
        }],
        draw_costs: Vec::new(),
        from_other_build: false,
    };

    let same_build = merge_records(&base, on_disk);
    assert_eq!(same_build.shapes.len(), 2);
    assert_eq!(same_build.shapes[0].age, 0);
    assert!(same_build.shapes[0].first_screen);
    assert_eq!(same_build.shaders.len(), 2);
    assert_eq!(same_build.fixed.len(), 2);

    let from_old = PipelineRecords {
        from_other_build: true,
        ..base
    };
    let after_upgrade = merge_records(
        &from_old,
        PipelineRecords {
            shaders: vec![Recorded {
                entry: fresh_shader,
                age: 0,
                first_screen: false,
            }],
            ..PipelineRecords::default()
        },
    );
    assert!(!after_upgrade.from_other_build);
    assert_eq!(after_upgrade.shaders.len(), 1);
    assert_ne!(after_upgrade.shaders[0].entry, old_shader);
}

#[test]
fn independent_watchers_sharing_path_preserve_each_others_records() {
    struct TempFile(std::path::PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            if self.0.exists() {
                std::fs::remove_file(&self.0).expect("remove temp cache file");
            }
        }
    }

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/test-output/pipeline-persist");
    std::fs::create_dir_all(&dir).expect("create test output dir");
    let path = dir.join(format!("cranpose-persist-merge-{}.bin", std::process::id()));
    let _cleanup = TempFile(path.clone());
    if path.exists() {
        std::fs::remove_file(&path).expect("clear stale temp cache file");
    }

    let build_key = [7u8; crate::pipeline_disk_cache::BUILD_KEY_LEN];
    let make_job = |label: &'static str| {
        let recorder = crate::pipeline_recorder::PipelineRecorder::default();
        recorder.note_fixed(label, true);
        recorder.note_frame_drawn();
        super::WatcherJob {
            cache: None,
            #[cfg(vulkan_spirv_cache)]
            spirv_cache: None,
            path: path.clone(),
            previous: Arc::default(),
            recorder,
            build_key,
            written: 0,
            records_written: None,
            seen: None,
            stopped: Arc::new(AtomicBool::new(false)),
        }
    };

    let mut job_a = make_job("watcher_a_pipe");
    let mut job_b = make_job("watcher_b_pipe");
    job_a.persist_at_exit();
    job_b.persist_at_exit();
    let stored =
        crate::pipeline_disk_cache::read_records(&path, build_key).expect("merged cache file");
    assert!(
        stored
            .fixed
            .iter()
            .any(|entry| entry.entry == "watcher_a_pipe")
    );
    assert!(
        stored
            .fixed
            .iter()
            .any(|entry| entry.entry == "watcher_b_pipe")
    );
}
