//! Pure-Rust wire decoding for `CranposeExternalBrowsers` results.

use cranpose_services::{ExternalBrowser, UriHandlerError};

pub(crate) const ANDROID_OPEN_URI_OK: i32 = 0;
pub(crate) const ANDROID_OPEN_URI_UNKNOWN_BROWSER: i32 = 1;

pub(crate) fn decode_browser_list(raw: &str) -> Vec<ExternalBrowser> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(id) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(display_name) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let is_default = parts.next().is_some_and(|flag| flag.trim() == "1");
        out.push(ExternalBrowser {
            id: id.to_owned(),
            display_name: display_name.to_owned(),
            is_default,
        });
    }
    out
}

pub(crate) fn decode_open_result(
    code: i32,
    browser_id: Option<&str>,
) -> Result<(), UriHandlerError> {
    match code {
        ANDROID_OPEN_URI_OK => Ok(()),
        ANDROID_OPEN_URI_UNKNOWN_BROWSER => Err(UriHandlerError::UnknownBrowser(
            browser_id.unwrap_or_default().to_owned(),
        )),
        other => Err(UriHandlerError::OpenFailed(format!(
            "Android browser launcher failed with code {other}"
        ))),
    }
}

#[cfg(test)]
#[path = "tests/external_browsers_wire_tests.rs"]
mod tests;
