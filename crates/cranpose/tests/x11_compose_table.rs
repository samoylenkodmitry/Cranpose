// The X input method parses the Compose table of the locale at each start. An
// app keeps the parsed table with its caches, and its next start reads that.

#![forbid(unsafe_code)]

#[path = "support/display_test.rs"]
mod display_test;
#[cfg(target_os = "linux")]
#[path = "support/x11_probe.rs"]
mod x11_probe;

fn main() {
    display_test::run("a_second_start_reads_the_table_of_the_first", || {
        #[cfg(target_os = "linux")]
        linux::starts_the_app_twice();
    });
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "the test hands each of its runs its folder in the environment"
)]
mod linux {
    use std::{
        env, fs,
        path::{Path, PathBuf},
        process::Command,
        time::SystemTime,
    };

    use cranpose::{AppLauncher, Box as ComposeBox, BoxSpec, Color, Modifier};

    use super::x11_probe::{self, CloseOnDrop};

    const APP: &str = "x11-compose-table";
    const SHOWS_THE_WINDOW: &str = "X11_COMPOSE_TABLE_APP";

    fn show_the_window() {
        AppLauncher::new()
            .with_title(APP)
            .with_application_id(APP)
            .with_size(120, 80)
            .with_developer_inspector(false)
            .try_run(|| {
                ComposeBox(
                    Modifier::empty()
                        .size_points(40.0, 40.0)
                        .background(Color(0.2, 0.4, 0.8, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            })
            .expect("the app runs on X11");
    }

    fn start_and_close(caches: &Path) {
        let (conn, root, existing) = x11_probe::connect_display();
        let mut app = Command::new(env::current_exe().expect("the test's own path"))
            .arg("--ignored")
            .env(SHOWS_THE_WINDOW, "1")
            .env("XDG_CACHE_HOME", caches)
            .env("LC_ALL", "C.UTF-8")
            .env_remove("XCOMPOSECACHE")
            .env_remove("XMODIFIERS")
            .spawn()
            .expect("the app starts");
        let window = x11_probe::find_mapped_window(&conn, root, &existing, APP)
            .unwrap_or_else(|message| panic!("{message}"));
        drop(CloseOnDrop::new(&conn, window));
        assert!(app.wait().expect("the app ends").success(), "a clean end");
    }

    fn kept_tables(caches: &Path) -> Vec<(PathBuf, SystemTime)> {
        fs::read_dir(caches.join(APP).join("compose-table"))
            .expect("a folder for the parsed table")
            .map(|entry| {
                let entry = entry.expect("an entry of the folder");
                let written = entry.metadata().and_then(|file| file.modified());
                (entry.path(), written.expect("the time of the file"))
            })
            .collect()
    }

    pub(super) fn starts_the_app_twice() {
        if env::var_os(SHOWS_THE_WINDOW).is_some() {
            show_the_window();
            return;
        }
        let caches = env::temp_dir().join(format!("{APP}-{}", std::process::id()));
        start_and_close(&caches);
        let first = kept_tables(&caches);
        start_and_close(&caches);
        let second = kept_tables(&caches);
        fs::remove_dir_all(&caches).expect("the folder goes");
        assert_eq!(first.len(), 1, "the first start keeps one table");
        assert_eq!(first, second, "the second start reads it and writes none");
    }
}
