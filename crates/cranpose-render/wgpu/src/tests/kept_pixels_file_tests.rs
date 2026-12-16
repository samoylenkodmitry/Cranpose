use std::path::Path;

use super::*;

// Eight outputs of this size fill a 32 MiB test file.
const LEN: u32 = 4 << 20;
const TEST_LIMIT: u64 = 32 << 20;

fn drawn(key: u64, launch: u32) -> Drawn {
    Drawn {
        head: Head {
            key,
            format: 0,
            width: 1024,
            height: 1024,
            last: launch,
            len: LEN,
        },
        bytes: vec![(key & 0xff) as u8; LEN as usize],
    }
}

// Writes what `launch` draws in `bursts`, each after the one before it
// paused, after the launch used the earlier outputs `used`.
fn run_launch(path: &Path, launch: u32, used: &[u64], bursts: &[&[u64]]) {
    let mut writer = Writer::spawn_with_limit(path.to_path_buf(), launch, TEST_LIMIT)
        .expect("the writer thread");
    let used: HashSet<u64> = used.iter().copied().collect();
    for (at, keys) in bursts.iter().enumerate() {
        if at > 0 {
            #[expect(
                clippy::disallowed_methods,
                reason = "waits past the writer's quiet window so each burst flushes separately"
            )]
            std::thread::sleep(QUIET + Duration::from_millis(200));
        }
        let outputs = keys.iter().map(|&key| drawn(key, launch)).collect();
        assert!(writer.send(outputs, used.clone()));
    }
}

fn kept_keys(path: &Path) -> HashSet<u64> {
    let file = File::open(path).expect("the file");
    let (_, _, index) = read_index(file).expect("a file of this layout");
    index.into_keys().collect()
}

// A new build draws its outputs afresh over a file full of the outputs the
// builds before it drew. Each burst it draws must reach the file, so its
// next launch draws none of them again.
#[test]
fn a_launch_keeps_every_output_it_draws_in_a_full_file() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/test-output/kept-pixels");
    std::fs::create_dir_all(&dir).expect("the test output folder");
    let path = dir.join(format!("{}.pixels", std::process::id()));
    run_launch(&path, 1, &[], &[&[1, 2, 3, 4, 5, 6, 7, 8]]);
    assert_eq!(kept_keys(&path).len(), 8, "eight outputs fill the file");
    run_launch(&path, 2, &[1, 2], &[&[101], &[102, 103]]);
    let kept = kept_keys(&path);
    std::fs::remove_file(&path).expect("remove temporary kept-pixels file");
    for key in [101, 102, 103] {
        assert!(
            kept.contains(&key),
            "output {key} drawn by launch 2 is missing: {kept:?}"
        );
    }
    for key in [1, 2] {
        assert!(
            kept.contains(&key),
            "output {key} used by launch 2 is missing: {kept:?}"
        );
    }
    assert_eq!(kept.len(), 8, "the file stays full: {kept:?}");
}

// A launch must be able to read back outputs written earlier in the same
// launch (both from the initial replace and subsequent appends) via the
// published handle and index, without restarting.
#[test]
fn writer_publishes_readable_offsets_for_replaced_and_appended_batches() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/test-output/kept-pixels");
    std::fs::create_dir_all(&dir).expect("the test output folder");
    let path = dir.join(format!("{}_publish.pixels", std::process::id()));
    drop(std::fs::remove_file(&path));
    let mut writer =
        Writer::spawn_with_limit(path.clone(), 1, TEST_LIMIT).expect("the writer thread");
    let mut used = HashSet::default();
    used.insert(11);
    assert!(writer.send(vec![drawn(11, 1)], used.clone()));
    writer.flush();
    let Some(Published::Replaced {
        mut file,
        mut index,
    }) = writer.try_recv_published()
    else {
        panic!("first write must publish Replaced");
    };
    used.insert(22);
    used.insert(33);
    assert!(writer.send(vec![drawn(22, 1), drawn(33, 1)], used));
    writer.flush();
    match writer.try_recv_published() {
        Some(Published::Appended(entries)) => {
            for (key, entry) in entries {
                index.insert(key, entry);
            }
        }
        _ => panic!("second write within limit must publish Appended"),
    }
    let mut buf = vec![0u8; 16];
    for key in [11_u64, 22, 33] {
        let entry = index.get(&key).copied().expect("published key");
        file.seek(SeekFrom::Start(entry.offset)).expect("seek");
        file.read_exact(&mut buf).expect("read published bytes");
        assert!(
            buf.iter().all(|&b| b == (key & 0xff) as u8),
            "published bytes for key {key} corrupted: {buf:?}"
        );
    }
    drop(writer);
    std::fs::remove_file(&path).expect("remove temporary kept-pixels file");
}

#[test]
fn streaming_replace_preserves_multi_chunk_entries_and_flush_timeout_succeeds() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/test-output/kept-pixels");
    std::fs::create_dir_all(&dir).expect("the test output folder");
    let path = dir.join(format!("{}_stream.pixels", std::process::id()));
    drop(std::fs::remove_file(&path));
    let payload_len = u32::try_from(COPY_CHUNK_BYTES * 3 + 1234).expect("payload fits u32");
    let make_pattern = |key: u64| {
        let key_usize = usize::try_from(key).expect("small test key");
        Drawn {
            head: Head {
                key,
                format: 0,
                width: 256,
                height: payload_len / 256,
                last: 1,
                len: payload_len,
            },
            bytes: (0..payload_len as usize)
                .map(|i| {
                    u8::try_from(i.wrapping_mul(31).wrapping_add(key_usize) & 0xff)
                        .expect("masked byte fits u8")
                })
                .collect(),
        }
    };
    let expected = make_pattern(7).bytes;
    {
        let mut writer =
            Writer::spawn_with_limit(path.clone(), 1, TEST_LIMIT).expect("the writer thread");
        let mut used = HashSet::default();
        used.insert(7);
        assert!(writer.send(vec![make_pattern(7)], used));
        assert!(writer.flush_timeout(Duration::from_secs(5)));
    }
    {
        let mut writer =
            Writer::spawn_with_limit(path.clone(), 2, TEST_LIMIT).expect("the writer thread");
        let mut used = HashSet::default();
        used.insert(7);
        used.insert(9);
        assert!(writer.send(vec![make_pattern(9)], used));
        assert!(writer.flush_timeout(Duration::from_secs(5)));
        let Some(Published::Replaced { mut file, index }) = writer.try_recv_published() else {
            panic!("second launch first write must replace and carry over earlier entry");
        };
        let entry = index.get(&7).copied().expect("carried-over key 7");
        let mut actual = vec![0u8; payload_len as usize];
        file.seek(SeekFrom::Start(entry.offset)).expect("seek");
        file.read_exact(&mut actual).expect("read");
        assert_eq!(actual, expected, "streaming copy must preserve every byte");
    }
    std::fs::remove_file(&path).expect("remove temporary kept-pixels file");
}

#[test]
fn ckp2_blob_codec_round_trips_caps_budget_expires_old_and_handles_truncation() {
    let make = |key: u64, last: u32, size: u32| Drawn {
        head: Head {
            key,
            format: 42,
            width: 4,
            height: size / 16,
            last,
            len: size,
        },
        bytes: vec![(key & 0xff) as u8; size as usize],
    };
    let mut entries = HashMap::default();
    entries.insert(1, make(1, 40, 64));
    entries.insert(2, make(2, 40, 64));
    entries.insert(3, make(3, 1, 64));
    let mut used = HashSet::default();
    used.insert(1);

    // Budget of 96 B holds one 64 B entry (prioritizing `used` key 1);
    // launch 50 expires key 3 (age 49 >= KEPT_LAUNCHES).
    let blob = encode_blob(50, 96, &entries, &used);
    let (launch, decoded) = decode_blob(&blob).expect("valid CKP2 blob");
    assert_eq!(launch, 50);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[&1].head.last, 50);
    assert_eq!(decoded[&1].bytes, vec![1u8; 64]);

    // Larger budget keeps both active entries and still drops expired key 3.
    let blob_full = encode_blob(50, 1024, &entries, &used);
    let (_, decoded_full) = decode_blob(&blob_full).expect("valid CKP2 full blob");
    assert!(decoded_full.contains_key(&1));
    assert!(decoded_full.contains_key(&2));
    assert!(!decoded_full.contains_key(&3));

    // Wrong magic / version is rejected; truncated tail drops only the torn entry.
    assert!(decode_blob(b"NOPE123456789012").is_none());
    let truncated = &blob_full[..blob_full.len() - 5];
    let (_, partial) = decode_blob(truncated).expect("header + intact prefix stay readable");
    assert_eq!(partial.len(), 1);
}
