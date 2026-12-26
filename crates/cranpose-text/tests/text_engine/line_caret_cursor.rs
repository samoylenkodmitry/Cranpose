use cranpose_text::{
    CaretDirection, FontFamilyResolver, ParagraphStyle, TextAlign, TextDirection, TextLayout,
    TextLayoutOptions,
};

use crate::fonts::{ARABIC_VF, ROBOTO, TEST_SPACE_KERNS, lay_out, typeface};

fn unwrapped_with(
    resolver: &FontFamilyResolver,
    text: &str,
    direction: TextDirection,
) -> TextLayout {
    lay_out(
        resolver,
        text,
        &ParagraphStyle {
            text_direction: direction,
            ..ParagraphStyle::default()
        },
        f32::INFINITY,
        TextLayoutOptions::default(),
    )
}

fn assert_cursor_matches_line(laid: &TextLayout, text: &str, line: usize, label: &str) {
    let start = laid.line_start(line);
    let end = laid.line_end(line);
    let slice = text.get(start..end).expect("line bounds are valid UTF-8");
    let mut offsets: Vec<usize> = slice.char_indices().map(|(idx, _)| start + idx).collect();
    offsets.push(end);

    let single_line = laid.line_count() == 1;
    let directions: &[CaretDirection] = if single_line {
        &[CaretDirection::Primary, CaretDirection::Secondary]
    } else {
        &[CaretDirection::Primary]
    };

    for &direction in directions {
        let mut cursor = laid.line_caret_cursor(line);
        for &offset in &offsets {
            let expected = if direction == CaretDirection::Primary {
                laid.horizontal_position_on_line(line, offset)
            } else {
                laid.horizontal_position(offset, direction)
            };
            let actual = cursor.position_with_direction(offset, direction);
            assert!(
                (actual - expected).abs() <= 1e-3,
                "{label} ({direction:?}) offset={offset}: cursor={actual} expected={expected}"
            );
        }

        // Stepping backwards from the end resets cleanly and remains exact.
        for &offset in offsets.iter().rev().step_by(3) {
            let expected = if direction == CaretDirection::Primary {
                laid.horizontal_position_on_line(line, offset)
            } else {
                laid.horizontal_position(offset, direction)
            };
            let actual = cursor.position_with_direction(offset, direction);
            assert!(
                (actual - expected).abs() <= 1e-3,
                "{label} reverse ({direction:?}) offset={offset}: cursor={actual} expected={expected}"
            );
        }
    }
}

#[test]
fn long_single_line_caret_cursor_matches_reference_for_multibyte_combining_and_ligatures() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(TEST_SPACE_KERNS)]);
    // Mix ASCII, ligatures ("fi", "fl"), multi-byte Latin ("café"), and combining marks ("e\u{0301}").
    let unit = "fi fl cafe\u{0301} café alpha beta ";
    let text = unit.repeat(160); // > 4,800 chars on a single unwrapped line
    let laid = unwrapped_with(&resolver, &text, TextDirection::Ltr);
    assert_eq!(laid.line_count(), 1, "unwrapped long line stays on line 0");

    let mut cursor = laid.line_caret_cursor(0);
    let mut prev_x = f32::NEG_INFINITY;
    let mut positions = Vec::with_capacity(text.chars().count() + 1);
    for (offset, _) in text.char_indices().chain([(text.len(), ' ')]) {
        let x = cursor.position(offset);
        assert!(
            x >= prev_x - 1e-4,
            "LTR caret positions stay non-decreasing at offset={offset}: prev={prev_x}, cur={x}"
        );
        prev_x = x;
        positions.push((offset, x));
    }

    // Spot-check start, interior (including inside combining/ligature clusters), and end
    // against single-point `horizontal_position_on_line`.
    let step = (positions.len() / 64).max(1);
    for &(offset, actual) in positions
        .iter()
        .take(40)
        .chain(positions.iter().step_by(step))
        .chain(positions.iter().rev().take(20))
    {
        let expected = laid.horizontal_position_on_line(0, offset);
        assert!(
            (actual - expected).abs() <= 1e-3,
            "long single line mismatch at offset={offset}: cursor={actual} expected={expected}"
        );
    }
    assert!(
        (positions.last().expect("non-empty").1 - laid.line_right(0)).abs() <= 0.1,
        "final caret reaches line_right"
    );

    // Dedicated GSUB ligature font ("fi" and "aa" join into single-glyph clusters).
    let ligature_resolver = FontFamilyResolver::new([typeface(TEST_SPACE_KERNS)]);
    let ligature_text = "fi aa fi ".repeat(200);
    let ligature_laid = unwrapped_with(&ligature_resolver, &ligature_text, TextDirection::Ltr);
    assert_eq!(
        ligature_laid.line_count(),
        1,
        "unwrapped ligature line stays on line 0"
    );
    let mut lig_cursor = ligature_laid.line_caret_cursor(0);
    let lig_positions: Vec<(usize, f32)> = ligature_text
        .char_indices()
        .chain([(ligature_text.len(), ' ')])
        .map(|(offset, _)| (offset, lig_cursor.position(offset)))
        .collect();
    let lig_step = (lig_positions.len() / 48).max(1);
    for &(offset, actual) in lig_positions
        .iter()
        .take(30)
        .chain(lig_positions.iter().step_by(lig_step))
        .chain(lig_positions.iter().rev().take(12))
    {
        let expected = ligature_laid.horizontal_position_on_line(0, offset);
        assert!(
            (actual - expected).abs() <= 1e-3,
            "ligature single line mismatch at offset={offset}: cursor={actual} expected={expected}"
        );
    }
}

#[test]
fn rtl_and_bidi_lines_caret_cursor_matches_primary_and_secondary_positions() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);

    let long_rtl = "مرحبا بالعالم ".repeat(120);
    let rtl_laid = unwrapped_with(&resolver, &long_rtl, TextDirection::Content);
    assert_eq!(rtl_laid.line_count(), 1, "long RTL line stays on line 0");
    let mut cursor = rtl_laid.line_caret_cursor(0);
    let mut prev_x = f32::INFINITY;
    let mut samples = Vec::new();
    for (offset, _) in long_rtl.char_indices().chain([(long_rtl.len(), ' ')]) {
        let x = cursor.position(offset);
        assert!(
            x <= prev_x + 1e-4,
            "RTL caret positions stay non-increasing at offset={offset}: prev={prev_x}, cur={x}"
        );
        prev_x = x;
        samples.push((offset, x));
    }
    let step = (samples.len() / 32).max(1);
    for &(offset, actual) in samples
        .iter()
        .take(24)
        .chain(samples.iter().step_by(step))
        .chain(samples.iter().rev().take(16))
    {
        let expected = rtl_laid.horizontal_position_on_line(0, offset);
        assert!(
            (actual - expected).abs() <= 1e-3,
            "long RTL mismatch at offset={offset}: cursor={actual} expected={expected}"
        );
    }

    for (label, text, direction) in [
        ("ltr_with_rtl_run", "abc مرحبا def", TextDirection::Ltr),
        ("rtl_with_ltr_run", "مرحبا abc بالعالم", TextDirection::Rtl),
        (
            "ligatures_and_combining",
            "fi fl office e\u{0301} a\u{0308} café",
            TextDirection::Ltr,
        ),
    ] {
        let laid = unwrapped_with(&resolver, text, direction);
        assert_cursor_matches_line(&laid, text, 0, label);
    }
}

#[test]
fn justified_wrapped_lines_caret_cursor_matches_word_spacing() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let laid = lay_out(
        &resolver,
        text,
        &ParagraphStyle {
            text_direction: TextDirection::Ltr,
            text_align: TextAlign::Justify,
            ..ParagraphStyle::default()
        },
        180.0,
        TextLayoutOptions::default(),
    );
    assert!(
        laid.line_count() >= 2,
        "narrow justified paragraph wraps across lines"
    );
    for line in 0..laid.line_count() {
        assert_cursor_matches_line(&laid, text, line, "justified");
    }
}
