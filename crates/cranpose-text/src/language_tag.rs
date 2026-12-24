// The two letters that name the language of the BCP 47 tag `tag`, in lower
// case; `None` for a language named by three.
pub(crate) fn language_code(tag: &str) -> Option<[u8; 2]> {
    match tag.as_bytes() {
        [first, second] | [first, second, b'-' | b'_', ..] => {
            Some([first.to_ascii_lowercase(), second.to_ascii_lowercase()])
        }
        _ => None,
    }
}
