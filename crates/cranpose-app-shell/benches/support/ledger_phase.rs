use std::io::{IoSlice, Write};

// Begins a phase of the steady-frame ledger (scripts/perf/steady_ledger.py)
// with a `steady_frames: phase NAME` line on stderr. The line goes out in one
// write: valgrind prints the allocator calls of other threads between the
// writes of `eprintln!`, which splits the line and loses the phase.
pub(crate) fn begin_ledger_phase(phase: &str) {
    const START: &[u8] = b"steady_frames: phase ";
    let line = [
        IoSlice::new(START),
        IoSlice::new(phase.as_bytes()),
        IoSlice::new(b"\n"),
    ];
    let written = std::io::stderr()
        .write_vectored(&line)
        .expect("stderr takes the phase line");
    assert_eq!(
        written,
        START.len() + phase.len() + 1,
        "the phase line goes out whole"
    );
}
