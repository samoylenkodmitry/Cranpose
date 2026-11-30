use std::path::Path;

use super::*;

// Eight outputs of this size fill the file.
const LEN: u32 = 4 << 20;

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
        bytes: vec![0; LEN as usize],
    }
}

// Writes what `launch` draws in `bursts`, each after the one before it
// paused, after the launch used the earlier outputs `used`.
fn run_launch(path: &Path, launch: u32, used: &[u64], bursts: &[&[u64]]) {
    let writer = Writer::spawn(path.to_path_buf(), launch).expect("the writer thread");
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
        writer.send(outputs, used.clone());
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
