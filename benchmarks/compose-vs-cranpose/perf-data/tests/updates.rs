use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const CHILD_ENV: &str = "PERF_DATA_UPDATES_STRESS_CHILD";
const FRAMES: u32 = 2_000;
const NOISE: &[u8] = b"[2026-11-29 02:18:27.974] [MANGOHUD] [error] concurrent stderr line\n";

#[cfg(unix)]
fn run_child() {
    let mut noise_fd = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/stderr")
        .expect("open /dev/stderr for concurrent writes");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_noise = Arc::clone(&stop);
    let noise = std::thread::spawn(move || {
        while !stop_noise.load(Ordering::Relaxed) {
            let _ = noise_fd.write_all(NOISE);
        }
    });
    for frame in 1..=FRAMES {
        perf_data::updates::shown(frame);
    }
    stop.store(true, Ordering::Relaxed);
    noise.join().expect("noise thread exits cleanly");
}

#[test]
#[cfg(unix)]
fn updates_shown_writes_complete_lines_under_concurrent_stderr_noise() {
    if std::env::var_os(CHILD_ENV).is_some() {
        run_child();
        return;
    }

    let exe = std::env::current_exe().expect("test binary path");
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("updates_shown_writes_complete_lines_under_concurrent_stderr_noise")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .env("PERF_UPDATES", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn updates writer child");

    let stderr = child.stderr.take().expect("child stderr pipe");
    let mut seen = Vec::with_capacity(FRAMES as usize);
    for line in BufReader::new(stderr).lines() {
        let line = line.expect("read child stderr line");
        if line.contains("PERF update") {
            let rest = line
                .strip_prefix("PERF update ")
                .unwrap_or_else(|| panic!("interleaved prefix in PERF update line: {line:?}"));
            let frame: u32 = rest
                .parse()
                .unwrap_or_else(|_| panic!("split or interleaved PERF update line: {line:?}"));
            seen.push(frame);
        }
    }
    let status = child.wait().expect("wait for child");
    assert!(status.success(), "child exited with {status}");
    let expected: Vec<u32> = (1..=FRAMES).collect();
    assert_eq!(
        seen, expected,
        "every PERF update frame must arrive intact and in order"
    );
}
