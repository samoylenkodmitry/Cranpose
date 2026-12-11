// Nested panels, each with a row of labelled chips above the next panel, as
// the gauntlet's deep clusters draw them: a chip's glyph masks end in rows
// that hold no coverage, so the next panel's background shares no pixel
// with the chip's text and joins the shapes drawn before it.

use cranpose_ui::{
    LinearArrangement,
    text::{SpanStyle, TextUnit},
    widgets::{Column, ColumnSpec, Row, RowSpec},
};
use support::page::*;

use crate::support;

const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
const PAGE: Color = Color(0.08, 0.09, 0.15, 1.0);
const PANELS: [Color; 2] = [Color(0.16, 0.18, 0.26, 1.0), Color(0.2, 0.22, 0.32, 1.0)];
const CHIPS: [Color; 3] = [
    Color(0.8, 0.3, 0.3, 1.0),
    Color(0.3, 0.7, 0.4, 1.0),
    Color(0.3, 0.4, 0.8, 1.0),
];

// The gauntlet's deep cluster scale at which the chips' glyph masks end in
// rows without coverage that reach into the next panel.
const SCALE: f32 = 0.16;
const DEPTH: usize = 12;

#[composable]
fn Level(remaining: usize, s: f32) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(PANELS[remaining % 2])
            .rounded_corners(4.0 * s)
            .padding_each(3.0 * s, 1.0 * s, 1.0 * s, 1.0 * s),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(1.0 * s)),
        move || {
            Row(
                Modifier::empty().fill_max_width(),
                RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(2.0 * s)),
                move || {
                    for chip in 0..3 {
                        Text(
                            format!("C0.L{remaining}.{chip}"),
                            Modifier::empty()
                                .weight(1.0)
                                .background(CHIPS[(remaining + chip) % 3])
                                .rounded_corners(2.0 * s),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(Color::WHITE),
                                font_size: TextUnit::Sp(9.0 * s),
                                ..Default::default()
                            }),
                        );
                    }
                },
            );
            if remaining > 0 {
                Level(remaining - 1, s);
            }
        },
    );
}

#[composable]
fn OneLevel() {
    FramePage(WIDTH, HEIGHT, PAGE, || Level(1, SCALE));
}

#[composable]
fn DeepLevels() {
    FramePage(WIDTH, HEIGHT, PAGE, || Level(DEPTH, SCALE));
}

#[test]
fn nested_panels_with_labels_draw_in_calls_that_do_not_grow_with_depth() {
    let (Some((_, shallow)), Some((_, deep))) = (
        support::warm_app_frame(OneLevel, WIDTH, HEIGHT),
        support::warm_app_frame(DeepLevels, WIDTH, HEIGHT),
    ) else {
        return;
    };
    assert!(
        deep.draw_calls <= shallow.draw_calls,
        "{DEPTH} nested panels drew in {} calls, one in {}",
        deep.draw_calls,
        shallow.draw_calls
    );
}
