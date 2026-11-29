// The frames a screen moves on to, one line each, for a harness that counts
// the app's own content updates beside the presents a tool outside it counts
// (`linux.py` with MangoHud). Only a launch with `PERF_UPDATES` in its
// environment writes them.

use std::{io::Write, sync::OnceLock};

static COUNTED: OnceLock<bool> = OnceLock::new();

// Writes `PERF update FRAME\n` to stderr in a single `write` call when the
// launch counts updates: the screen shows frame `frame`, new content, from now
// on. Formatting into one buffer keeps the whole line within POSIX `PIPE_BUF`
// so concurrent stderr writes from MangoHud cannot split the prefix from the
// frame number.
pub fn shown(frame: u32) {
    if *COUNTED.get_or_init(|| std::env::var_os("PERF_UPDATES").is_some()) {
        let mut buf = [0u8; 32];
        let mut cursor = std::io::Cursor::new(&mut buf[..]);
        if writeln!(cursor, "PERF update {frame}").is_ok() {
            let len = cursor.position() as usize;
            let _ = std::io::stderr().write_all(&buf[..len]);
        }
    }
}
