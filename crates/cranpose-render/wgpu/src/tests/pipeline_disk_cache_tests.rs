use std::sync::{Arc, atomic::AtomicBool};

use web_time::{Duration, Instant};

use super::{PersistSignal, Wake};

#[test]
fn a_burst_of_pipelines_is_written_once_it_pauses() {
    let signal = PersistSignal::new();
    let stopped = AtomicBool::new(false);
    for _ in 0..3 {
        signal.note_change();
    }
    assert_eq!(
        signal.wait_for_quiet(0, Duration::from_millis(20), &stopped),
        Wake::Quiet(3)
    );
}

#[test]
fn a_build_inside_the_quiet_period_restarts_it() {
    let signal = Arc::new(PersistSignal::new());
    let stopped = AtomicBool::new(false);
    signal.note_change();
    let late = Arc::clone(&signal);
    let started = Instant::now();
    let builder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        late.note_change();
        Instant::now()
    });
    let wake = signal.wait_for_quiet(0, Duration::from_millis(400), &stopped);
    let finished = Instant::now();
    let noted_at = builder.join().expect("builder thread completes");
    assert_eq!(wake, Wake::Quiet(2), "the late build joins the burst");
    assert!(
        finished.saturating_duration_since(noted_at) >= Duration::from_millis(380),
        "quiet period must restart after the late change"
    );
    assert!(
        finished.saturating_duration_since(started) >= Duration::from_millis(450),
        "total wait must include the late change and its quiet period"
    );
}

#[test]
fn stopping_wakes_a_watcher_with_nothing_to_write() {
    let signal = Arc::new(PersistSignal::new());
    let stopped = Arc::new(AtomicBool::new(false));
    let stopper = {
        let signal = Arc::clone(&signal);
        let stopped = Arc::clone(&stopped);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            signal.stop(&stopped);
        })
    };
    let started = Instant::now();
    let wake = signal.wait_for_quiet(0, Duration::from_secs(60), &stopped);
    assert!(stopper.join().is_ok());
    assert_eq!(wake, Wake::Stopped(0));
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn stopping_mid_burst_reports_the_unwritten_builds() {
    let signal = PersistSignal::new();
    let stopped = AtomicBool::new(false);
    signal.note_change();
    signal.note_change();
    signal.stop(&stopped);
    assert_eq!(
        signal.wait_for_quiet(0, Duration::from_secs(60), &stopped),
        Wake::Stopped(2)
    );
}

#[test]
fn builds_already_written_do_not_wake_the_watcher() {
    let signal = PersistSignal::new();
    let stopped = AtomicBool::new(false);
    signal.note_change();
    signal.stop(&stopped);
    assert_eq!(
        signal.wait_for_quiet(1, Duration::from_secs(60), &stopped),
        Wake::Stopped(1)
    );
}

#[test]
fn concurrent_atomic_writes_to_one_cache_file_do_not_collide() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/test-output/pipeline-disk-cache")
        .join(format!(
            "race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("unix epoch")
                .as_nanos()
        ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let target = Arc::new(dir.join("pipeline-cache.bin"));
    let barrier = Arc::new(std::sync::Barrier::new(8));

    let threads: Vec<_> = (0u8..8)
        .map(|worker| {
            let target = Arc::clone(&target);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let payload = vec![worker; 4096];
                barrier.wait();
                for _ in 0..25 {
                    super::write_atomic(&target, &payload).expect("atomic write must not collide");
                }
            })
        })
        .collect();

    for thread in threads {
        thread.join().expect("writer thread");
    }

    let final_bytes = std::fs::read(&*target).expect("final cache readable");
    assert_eq!(final_bytes.len(), 4096);
    assert!(
        final_bytes.iter().all(|&b| b == final_bytes[0]),
        "final cache must be a complete single write, not torn"
    );
    let entries: Vec<_> = std::fs::read_dir(&dir)
        .expect("read temp dir")
        .map(|entry| entry.expect("dir entry").file_name())
        .collect();
    assert_eq!(
        entries,
        vec![std::ffi::OsString::from("pipeline-cache.bin")],
        "no leftover temp files should remain: {entries:?}"
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
}
