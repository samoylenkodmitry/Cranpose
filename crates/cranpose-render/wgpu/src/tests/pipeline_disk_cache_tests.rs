use std::sync::Arc;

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

#[test]
fn atomic_multipart_write_concatenates_parts_without_copying() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/test-output/pipeline-disk-cache")
        .join(format!(
            "parts-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("unix epoch")
                .as_nanos()
        ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let target = dir.join("pipeline-cache.bin");
    let header = b"header-bytes-";
    let blob = vec![0xA5u8; 16_384];
    super::write_atomic_parts(&target, &[header, &blob]).expect("multipart atomic write");

    let written = std::fs::read(&target).expect("written cache readable");
    let mut expected = header.to_vec();
    expected.extend_from_slice(&blob);
    assert_eq!(
        written, expected,
        "multipart write must produce the exact concatenated bytes"
    );
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
}
