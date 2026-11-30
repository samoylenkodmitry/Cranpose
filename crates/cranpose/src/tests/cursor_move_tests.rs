use super::{CursorSelection, clamp_cursor_offset_utf16, vertical_cursor_offset_utf16};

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
