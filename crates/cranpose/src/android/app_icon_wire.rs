//! Pure-Rust wire codecs between `CranposeAppIcon.java` and `android/app_icon.rs`.

use cranpose_services::{AppIconError, AppIconOutcome};

const RESULT_APPLIED: i32 = 0;
const RESULT_UNKNOWN_ICON: i32 = 1;
const RESULT_UNSUPPORTED: i32 = 2;

pub(crate) fn decode_icon_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn decode_active_icon(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(crate) fn decode_set_result(
    code: i32,
    requested: Option<&str>,
) -> Result<AppIconOutcome, AppIconError> {
    match code {
        RESULT_APPLIED => Ok(AppIconOutcome::Applied),
        RESULT_UNKNOWN_ICON => Err(AppIconError::UnknownIcon(
            requested.unwrap_or_default().to_owned(),
        )),
        RESULT_UNSUPPORTED => Err(AppIconError::Unsupported),
        _ => Err(AppIconError::Failed(format!(
            "PackageManager returned status {code}"
        ))),
    }
}

#[cfg(test)]
#[path = "tests/app_icon_wire_tests.rs"]
mod tests;
