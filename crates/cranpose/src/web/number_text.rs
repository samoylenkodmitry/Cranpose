//! Numbers that the page's elements hold as text.

use wasm_bindgen::JsValue;

/// The number that the whole of `text` writes, if it writes one.
///
/// The browser reads it. The parser of the standard library brings a table of
/// powers into the page, 10 KB of its download.
pub(crate) fn number(text: &str) -> Option<f32> {
    // A blank text converts to zero.
    if text.trim().is_empty() {
        return None;
    }
    let number = JsValue::from_str(text).unchecked_into_f64();
    (!number.is_nan()).then_some(number as f32)
}
