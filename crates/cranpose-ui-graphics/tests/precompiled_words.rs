//! The words of a shader module survive the form in which an app carries them.

use std::borrow::Cow;

use cranpose_ui_graphics::PrecompiledWords;

fn plain(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn packed(words: &[u32]) -> PrecompiledWords {
    PrecompiledWords::Packed(Cow::Owned(PrecompiledWords::pack(&plain(words))))
}

#[test]
fn packed_words_come_back_at_each_length() {
    let mut words = vec![0, 0x0723_0203, u32::MAX];
    for bits in (7..32).step_by(7) {
        let first_longer: u32 = 1 << bits;
        words.extend([first_longer - 1, first_longer, first_longer + 1]);
    }
    assert_eq!(packed(&words).to_words(), words);
    assert_eq!(
        PrecompiledWords::Plain(Cow::Owned(plain(&words))).to_words(),
        words
    );
}

#[test]
fn both_forms_know_how_many_words_they_hold() {
    let words = [300, 7, u32::MAX];
    for form in [
        packed(&words),
        PrecompiledWords::Plain(Cow::Owned(plain(&words))),
    ] {
        assert!(form.holds(1) && form.holds(3), "{form:?}");
        assert!(!form.holds(4), "{form:?}");
    }
}

#[test]
fn a_part_of_a_word_is_no_module() {
    let words = [300, u32::MAX];
    let mut bytes = plain(&words);
    let mut short = PrecompiledWords::pack(&bytes);
    bytes.pop();
    short.pop();
    assert!(!PrecompiledWords::Plain(Cow::Owned(bytes)).holds(1));
    assert!(!PrecompiledWords::Packed(Cow::Owned(short)).holds(1));
    assert!(!PrecompiledWords::Packed(Cow::Borrowed(&[])).holds(1));
}
