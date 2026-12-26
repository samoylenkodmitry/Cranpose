// What a build script tells Cargo. Cargo reads one line for a message, so a
// text of several lines takes a directive for each.

use std::{collections::BTreeSet, fmt::Display, sync::Mutex};

#[expect(
    clippy::print_stdout,
    reason = "Cargo reads build-script directives from stdout"
)]
fn tell(directive: &str, message: &str) {
    for line in message.lines().filter(|line| !line.trim().is_empty()) {
        println!("cargo::{directive}={line}");
    }
}

/// Fails the build of the build script that calls it. Cargo shows every line
/// of `message`.
pub fn fail_build(message: impl Display) {
    tell("error", &message.to_string());
}

// Tells once in a build script that the build goes on without a tool of the
// system, with what the app loses by it.
pub(crate) fn warn_once(message: String) {
    static TOLD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut told = TOLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !told.contains(&message) {
        tell("warning", &message);
        told.insert(message);
    }
}
