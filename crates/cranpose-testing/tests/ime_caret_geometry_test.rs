// The geometry of a focused field that an input method reads: its carets, its
// ranges and the offset nearest to a point, in window coordinates.

use cranpose_foundation::text::OutputTransformation;
use cranpose_ui::{
    BasicTextFieldOptions, ImeCaretGeometry, Key, Modifiers, Point, Rect, TextFieldLineLimits,
    TextRange,
};

use crate::support_text_field::FocusedField;

fn tall_field(text: &'static str) -> FocusedField {
    FocusedField::new(
        text,
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 400,
            },
            ..BasicTextFieldOptions::default()
        },
    )
}

fn laid_out(field: &mut FocusedField) -> ImeCaretGeometry {
    field.shell.update();
    field.shell.ime_caret_geometry().expect("a focused field")
}

// The offset under the middle of the caret at `offset`.
fn hit(geometry: &ImeCaretGeometry, offset: usize) -> Option<usize> {
    let Rect { x, y, height, .. } = geometry.caret_rect(offset);
    geometry.closest_offset(Point::new(x, y + height / 2.0))
}

#[test]
fn carets_and_hits_agree_on_every_line() {
    let text = "ab\ncédé\n\nx😀y";
    let geometry = laid_out(&mut tall_field(text));
    for (offset, _) in text.char_indices() {
        assert_eq!(hit(&geometry, offset), Some(offset), "at {offset}");
    }
    assert_eq!(hit(&geometry, text.len()), Some(text.len()));
    assert_eq!(
        geometry.caret_rect(text.len() + 9),
        geometry.caret_rect(text.len()),
        "an offset past the text stands for its end"
    );

    let lines = [0, 3, 10, 11].map(|start| geometry.caret_rect(start));
    for pair in lines.windows(2) {
        assert!(pair[0].y + pair[0].height <= pair[1].y, "{lines:?}");
        assert_eq!(pair[0].x, pair[1].x, "{lines:?}");
    }
    let below = geometry.closest_offset(Point::new(lines[0].x, 4_000.0));
    assert_eq!(below, Some(11), "the last line is nearest");
}

#[test]
fn a_range_covers_its_part_of_each_line() {
    let geometry = laid_out(&mut tall_field("ab\n\ncd"));
    let rects = |start, end| geometry.selection_rects(TextRange::new(start, end));
    let caret = |offset| geometry.caret_rect(offset);

    assert_eq!(rects(0, 0), []);
    let [first] = rects(0, 2)[..] else {
        panic!("the first line alone: {:?}", rects(0, 2));
    };
    assert_eq!((first.x, first.y), (caret(0).x, caret(0).y));
    assert!((first.x + first.width - caret(2).x).abs() < 0.01);

    let [b, empty, c] = rects(1, 5)[..] else {
        panic!("three lines: {:?}", rects(1, 5));
    };
    assert_eq!((b.x, b.y), (caret(1).x, caret(1).y));
    assert_eq!(empty, caret(3), "an empty line is as narrow as a caret");
    assert_eq!((c.x, c.y), (caret(4).x, caret(4).y));
    assert!((c.x + c.width - caret(5).x).abs() < 0.01);

    assert_eq!(rects(2, 3), [], "a line break covers no text");
    assert_eq!(rects(3, 4), [empty], "the empty line alone");
    assert_eq!(geometry.range_rect(TextRange::new(2, 3)), caret(2));
    assert_eq!(geometry.range_rect(TextRange::new(4, 4)), caret(4));
    assert_eq!(
        geometry.range_rect(TextRange::new(5, 1)),
        b.union(empty).union(c),
        "the bounds of all its lines"
    );
}

#[test]
fn a_caret_where_a_line_wraps_ends_the_upper_line() {
    let text = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
    let geometry = laid_out(&mut tall_field(text));
    let top = geometry.caret_rect(0).y;
    let below = (0..=text.len())
        .find(|offset| geometry.caret_rect(*offset).y > top)
        .expect("the narrow field wraps the text");
    let wrap = below - 1;
    let (line, rest) = text.split_at(wrap);
    assert!(
        line.ends_with(' ') && !rest.starts_with(' '),
        "the line wraps before the word at {wrap}"
    );
    assert!(geometry.caret_rect(wrap).x > geometry.caret_rect(below).x);

    assert_eq!(geometry.selection_rects(TextRange::new(0, wrap)).len(), 1);
    let across = geometry.selection_rects(TextRange::new(1, wrap + 2));
    assert_eq!(across.len(), 2, "{across:?}");
    assert_eq!(across[1].y, geometry.caret_rect(below).y);
    assert_eq!(hit(&geometry, wrap + 2), Some(wrap + 2));
}

#[test]
fn a_right_to_left_line_runs_from_its_right_end() {
    let text = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let geometry = laid_out(&mut tall_field(text));
    let (start, end) = (geometry.caret_rect(0), geometry.caret_rect(text.len()));
    assert!(start.x > end.x, "{start:?} and {end:?}");
    assert_eq!(hit(&geometry, 4), Some(4));
    let first_letter = geometry.range_rect(TextRange::new(0, 2));
    assert_eq!(first_letter.x, geometry.caret_rect(2).x);
    assert!((first_letter.x + first_letter.width - start.x).abs() < 0.01);
}

#[test]
fn offsets_count_the_text_and_not_what_the_field_shows() {
    let mut field = FocusedField::new(
        "123456",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::SingleLine,
            output_transformation: Some(OutputTransformation::new(|_, changes| {
                changes.insert(3, " - ");
            })),
            ..BasicTextFieldOptions::default()
        },
    );
    let geometry = laid_out(&mut field);
    let width = |start: usize| geometry.caret_rect(start + 1).x - geometry.caret_rect(start).x;
    assert!(
        width(3) > width(0) * 1.5 || width(2) > width(0) * 1.5,
        "the shown break stands between the 3 and the 4"
    );
    for offset in 0..=6 {
        assert_eq!(hit(&geometry, offset), Some(offset));
    }
}

// iOS asks for places in the text of the last key before a frame lays that
// text out, so the offsets may be of a longer text with other characters.
#[test]
fn offsets_of_another_text_stand_for_the_nearest_place_before_them() {
    let same = |geometry: &ImeCaretGeometry, other: (usize, usize), own: (usize, usize)| {
        let (other, own) = (
            TextRange::new(other.0, other.1),
            TextRange::new(own.0, own.1),
        );
        assert_eq!(geometry.caret_rect(other.end), geometry.caret_rect(own.end));
        assert_eq!(geometry.range_rect(other), geometry.range_rect(own));
        assert_eq!(
            geometry.selection_rects(other),
            geometry.selection_rects(own)
        );
    };
    let plain = laid_out(&mut tall_field("é你\n😀"));
    same(&plain, (1, 4), (0, 2));
    same(&plain, (3, 8), (2, 6));
    same(&plain, (2, 14), (2, 10));
    same(&plain, (12, 14), (10, 10));

    let secret = OutputTransformation::mask('\u{2022}');
    let mut field = FocusedField::new(
        "é你",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::SingleLine,
            output_transformation: Some(secret),
            ..BasicTextFieldOptions::default()
        },
    );
    let masked = laid_out(&mut field);
    same(&masked, (0, 6), (0, 5));
    same(&masked, (6, 9), (5, 5));
    let inside = masked.caret_rect(3);
    assert!(inside == masked.caret_rect(2) || inside == masked.caret_rect(5));
}

#[test]
fn the_geometry_follows_an_edit_and_the_pan_of_a_long_text() {
    let note: &'static str = (0..300)
        .map(|line| format!("line {line:03}: alpha beta"))
        .collect::<Vec<_>>()
        .join("\n")
        .leak();
    let mut field = tall_field(note);
    let before = laid_out(&mut field).caret_rect(note.len());
    field.type_text("!");
    let typed = laid_out(&mut field);
    let after = typed.caret_rect(note.len() + 1);
    assert_eq!(after.y, before.y);
    assert!(after.x > before.x, "{before:?} and {after:?}");

    assert!(field.shell.set_cursor(after.x, after.y));
    assert!(field.shell.pointer_scrolled(0.0, 24.0));
    let panned = laid_out(&mut field).caret_rect(note.len() + 1);
    assert!((panned.y - after.y - 24.0).abs() < 0.01, "{panned:?}");
    assert_eq!(panned.x, after.x);
}

// How wide the window around the field is.
const WINDOW: f32 = 320.0;

// A line longer than its field scrolls sideways until the caret shows, which
// at the end of right-to-left text stands at the line's left.
#[test]
fn a_long_line_scrolls_to_its_caret_in_both_directions() {
    for word in ["word ", "\u{5E9}\u{5DC}\u{5D5}\u{5DD} "] {
        let text: &'static str = Box::leak(word.repeat(60).into_boxed_str());
        let mut field = FocusedField::new(
            text,
            BasicTextFieldOptions {
                line_limits: TextFieldLineLimits::SingleLine,
                ..BasicTextFieldOptions::default()
            },
        );
        for (key, offset) in [(Key::MoveHome, 0), (Key::MoveEnd, text.len())] {
            field.press(key, Modifiers::NONE);
            let geometry = laid_out(&mut field);
            let caret = geometry.caret_rect(offset);
            assert!(
                (0.0..=WINDOW).contains(&caret.x),
                "the caret at {offset} of {word:?} is outside the field: {caret:?}"
            );
        }
    }
}
