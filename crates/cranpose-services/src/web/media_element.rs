//! Times of a page's `<audio>` and `<video>` elements, which count in seconds
//! and answer NaN or infinity where there is no value.

use std::time::Duration;

/// A time that an element counts in seconds; zero where it has none.
pub fn seconds(value: f64) -> Duration {
    if value.is_finite() && value > 0.0 {
        Duration::from_secs_f64(value)
    } else {
        Duration::ZERO
    }
}

/// A length in seconds, or `None` while the element does not know it or plays
/// a live stream.
pub fn finite_seconds(value: f64) -> Option<Duration> {
    (value.is_finite() && value > 0.0).then(|| Duration::from_secs_f64(value))
}

/// The time up to which the element holds its data.
pub fn buffered_end(element: &web_sys::HtmlMediaElement) -> Option<Duration> {
    let ranges = element.buffered();
    let count = ranges.length();
    if count == 0 {
        return None;
    }
    ranges.end(count - 1).ok().map(seconds)
}
