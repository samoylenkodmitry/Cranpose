//! One-shot content work, such as reading a whole file, runs on the shared
//! bounded blocking executor: a burst of it never runs on more threads than
//! the executor has.

use std::{
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use cranpose_services::run_threaded;

#[test]
fn a_burst_of_content_work_runs_within_the_executor_threads() {
    let threads = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let callers: Vec<_> = (0..threads * 4)
        .map(|_| {
            let (running, most) = (Arc::clone(&running), Arc::clone(&most));
            thread::spawn(move || {
                pollster::block_on(run_threaded(move || {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(20));
                    running.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                }))
            })
        })
        .collect();
    for caller in callers {
        assert!(caller.join().expect("caller").is_ok());
    }
    let most = most.load(Ordering::SeqCst);
    assert!(
        most <= threads,
        "{most} jobs ran at once on {threads} threads"
    );
}

#[test]
fn discarding_one_save_preserves_the_other_writer_to_the_same_destination() {
    use cranpose_services::{BlockingSink, FileSink};
    let dir = tempfile::tempdir().expect("save directory");
    let target = dir.path().join("report");
    std::fs::write(&target, b"existing").expect("existing file");
    let mut first = FileSink::create(&target).expect("first writer");
    first.write(b"abandoned").expect("first write");
    let mut next = FileSink::create(&target).expect("second writer");
    next.write(b"new").expect("next write");
    drop(first);
    assert_eq!(std::fs::read(&target).expect("still intact"), b"existing");
    next.finish().expect("commit second save");
    assert_eq!(std::fs::read(&target).expect("saved file"), b"new");
    assert_eq!(
        std::fs::read_dir(dir.path()).expect("saved files").count(),
        1
    );
}

#[test]
fn saving_a_file_preserves_its_existing_partial_sibling() {
    use cranpose_services::{BlockingSink, FileSink};
    let dir = tempfile::tempdir().expect("save directory");
    let sibling = dir.path().join("report.partial");
    std::fs::write(&sibling, b"another document").expect("user file");
    let mut writer = FileSink::create(dir.path().join("report")).expect("writer");
    writer.write(b"new content").expect("write");
    writer.finish().expect("commit");
    assert_eq!(
        std::fs::read(sibling).expect("user file"),
        b"another document"
    );
}
