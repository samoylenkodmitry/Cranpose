// Android and the Apple platforms build in a service only when the build
// script declares it. The first call of another one has to name the line.

use std::sync::{Mutex, PoisonError};

use cranpose_services::{WearableError, app_updates_supported, wearable_peers};

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Lines;

impl log::Log for Lines {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() == log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            LINES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

fn lines_naming(call: &str) -> usize {
    LINES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|line| line.split(call).count() > 1)
        .count()
}

#[test]
fn the_first_call_of_an_undeclared_service_names_the_line_to_add() {
    log::set_logger(&Lines).expect("no other test of this binary sets a logger");
    log::set_max_level(log::LevelFilter::Warn);
    for _ in 0..3 {
        assert!(matches!(wearable_peers(), Err(WearableError::Unavailable)));
        assert!(!app_updates_supported());
    }
    assert_eq!(lines_naming("Use::wearable()"), 1);
    assert_eq!(lines_naming("Use::update()"), 1);
}
