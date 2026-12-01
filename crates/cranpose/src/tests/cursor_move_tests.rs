use super::{
    CursorSelection, clamp_cursor_offset_utf16, line_end_offset_utf16, line_home_offset_utf16,
    modified_char_sequence, special_key_sequence, vertical_cursor_offset_utf16,
};
use crate::input_method::KeyModifiers;

#[test]
fn horizontal_clamp_never_overshoots_start_or_end() {
    assert_eq!(
        clamp_cursor_offset_utf16("hello", "", CursorSelection::Caret, 1),
        0
    );
    assert_eq!(
        clamp_cursor_offset_utf16("hello", "", CursorSelection::Caret, 5),
        0
    );
    assert_eq!(
        clamp_cursor_offset_utf16("", "hello", CursorSelection::Caret, -1),
        0
    );
    assert_eq!(
        clamp_cursor_offset_utf16("", "hello", CursorSelection::Caret, -5),
        0
    );
    // Active selection at end or start still gets a 1-unit collapse step.
    assert_eq!(
        clamp_cursor_offset_utf16("hello", "", CursorSelection::Range, 1),
        1
    );
    assert_eq!(
        clamp_cursor_offset_utf16("", "hello", CursorSelection::Range, -1),
        -1
    );
    // Clamps to available chars and counts UTF-16 surrogate pairs accurately.
    assert_eq!(
        clamp_cursor_offset_utf16("hi", "a😀b", CursorSelection::Caret, 2),
        3
    );
    assert_eq!(
        clamp_cursor_offset_utf16("hi", "a😀b", CursorSelection::Caret, 10),
        4
    );
    assert_eq!(
        clamp_cursor_offset_utf16("a😀b", "hi", CursorSelection::Caret, -2),
        -3
    );
    assert_eq!(
        clamp_cursor_offset_utf16("a😀b", "hi", CursorSelection::Caret, -10),
        -4
    );
}

#[test]
fn vertical_moves_across_newlines_and_preserves_column() {
    assert_eq!(vertical_cursor_offset_utf16("hello\nworld", "", -1), -6);
    assert_eq!(vertical_cursor_offset_utf16("hi\nworld", "", -1), -6);
    assert_eq!(vertical_cursor_offset_utf16("one\n\nthree", "", -1), -6);
    assert_eq!(vertical_cursor_offset_utf16("one\n\nthree", "", -2), -7);
    assert_eq!(vertical_cursor_offset_utf16("hello", "\nworld", 1), 6);
    assert_eq!(vertical_cursor_offset_utf16("hello", "\nhi", 1), 3);
    assert_eq!(vertical_cursor_offset_utf16("a😀b\nc", "def", -1), -5);
}

#[test]
fn vertical_stays_put_on_single_short_line_and_wraps_long_paragraphs() {
    assert_eq!(vertical_cursor_offset_utf16("hello", "", -1), 0);
    assert_eq!(vertical_cursor_offset_utf16("hello", "", 1), 0);
    assert_eq!(vertical_cursor_offset_utf16("", "hello", -1), 0);
    assert_eq!(vertical_cursor_offset_utf16("", "hello", 1), 0);

    let long_before = "a".repeat(42);
    assert_eq!(vertical_cursor_offset_utf16(&long_before, "", -1), -36);
    let long_after = "b".repeat(42);
    assert_eq!(vertical_cursor_offset_utf16("abc", &long_after, 1), 36);
}

#[test]
fn home_end_and_modified_sequences_encode_terminal_controls() {
    assert_eq!(line_home_offset_utf16("first\nhello"), -5);
    assert_eq!(line_home_offset_utf16("a😀b"), -4);
    assert_eq!(line_home_offset_utf16("first\n"), 0);
    assert_eq!(line_end_offset_utf16("world\nnext"), 5);
    assert_eq!(line_end_offset_utf16("a😀b\n"), 4);
    assert_eq!(line_end_offset_utf16("\nnext"), 0);

    let ctrl = KeyModifiers {
        ctrl: true,
        alt: false,
        shift: false,
        meta: false,
    };
    let alt = KeyModifiers {
        ctrl: false,
        alt: true,
        shift: false,
        meta: false,
    };
    let ctrl_alt = KeyModifiers {
        ctrl: true,
        alt: true,
        shift: false,
        meta: false,
    };
    let meta = KeyModifiers {
        ctrl: false,
        alt: false,
        shift: false,
        meta: true,
    };
    assert_eq!(modified_char_sequence('c', ctrl), "\x03");
    assert_eq!(modified_char_sequence('d', ctrl), "\x04");
    assert_eq!(modified_char_sequence('z', ctrl), "\x1a");
    assert_eq!(modified_char_sequence('f', alt), "\x1bf");
    assert_eq!(modified_char_sequence('l', ctrl_alt), "\x1b\x0c");
    assert_eq!(modified_char_sequence('x', meta), "\x1bx");

    use crate::input_method::SpecialKey;
    assert_eq!(
        special_key_sequence(SpecialKey::F1, KeyModifiers::default()).as_deref(),
        Some("\x1bOP")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::F4, alt).as_deref(),
        Some("\x1b[1;3S")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::F5, KeyModifiers::default()).as_deref(),
        Some("\x1b[15~")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::F12, ctrl).as_deref(),
        Some("\x1b[24;5~")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::Insert, KeyModifiers::default()).as_deref(),
        Some("\x1b[2~")
    );
}
