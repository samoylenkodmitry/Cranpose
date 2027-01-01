#![expect(
    unsafe_code,
    reason = "libX11 reads the folder of its cache from the environment"
)]

use std::{env, fs, os::unix::fs::DirBuilderExt as _};

const CACHE_FOLDER: &str = "XCOMPOSECACHE";

// `winit` opens the X input method as it starts, and `libX11` parses the
// Compose table of the locale for it: 9 to 12 ms on an Intel i5-12400. With a
// folder to keep the result in, it does so once, and again after the table
// changes. An app that has started threads before Cranpose parses each time: a
// change of the environment is safe in a process of one thread alone.
pub(super) fn keep() {
    if env::var_os(CACHE_FOLDER).is_some() || !runs_one_thread() {
        return;
    }
    let Ok(folders) = cranpose_services::application_directories() else {
        return;
    };
    let folder = folders.cache.join("compose-table");
    if let Err(error) = fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
    {
        log::debug!("cranpose: no folder for the parsed Compose table: {error}");
        return;
    }
    // SAFETY: the process has no other thread, so none reads the environment.
    unsafe {
        env::set_var(CACHE_FOLDER, folder);
    }
}

fn runs_one_thread() -> bool {
    fs::read_dir("/proc/self/task").is_ok_and(|threads| threads.count() == 1)
}
