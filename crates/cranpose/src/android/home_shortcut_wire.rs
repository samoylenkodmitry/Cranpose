//! Pure-Rust wire decoder for `CranposeHomeShortcut.java` results.

use cranpose_services::{HomeShortcutError, HomeShortcutOutcome};

const RESULT_PINNED: i32 = 0;
const RESULT_PENDING_CONFIRMATION: i32 = 1;
const RESULT_UNSUPPORTED: i32 = 2;

pub(crate) fn decode_pin_result(code: i32) -> Result<HomeShortcutOutcome, HomeShortcutError> {
    match code {
        RESULT_PINNED => Ok(HomeShortcutOutcome::Pinned),
        RESULT_PENDING_CONFIRMATION => Ok(HomeShortcutOutcome::PendingConfirmation),
        RESULT_UNSUPPORTED => Err(HomeShortcutError::Unsupported),
        _ => Err(HomeShortcutError::Failed(format!(
            "ShortcutManager returned status {code}"
        ))),
    }
}

#[cfg(test)]
#[path = "tests/home_shortcut_wire_tests.rs"]
mod tests;
