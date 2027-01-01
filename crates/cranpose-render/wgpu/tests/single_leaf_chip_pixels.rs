// Pixel parity between a weighted rounded-corner text chip on the single-leaf
// fast path (`PassThrough* + TextModifierNode`) and the same tree forced onto
// the general modifier chain via `.padding(0.0)`.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::Renderer;
use cranpose_ui::{
    Box, BoxSpec, Color, Modifier, Row, RowSpec, Size, Text, TextStyle, VerticalAlignment,
};

use crate::support;

const WIDTH: u32 = 260;
const HEIGHT: u32 = 80;

#[derive(Clone, Copy, PartialEq)]
struct ChipFrame {
    row_width: f32,
    text: &'static str,
    weight: f32,
    show_background: bool,
}

fn render_sequence(force_general: bool, steps: &[ChipFrame]) -> Vec<Vec<u8>> {
    let (_lock, mut renderer) = support::headless_renderer_parts().expect("wgpu renderer");
    let context = cranpose_ui::AppContext::new();
    renderer.attach_app_context_services(&context);
    let slot: Rc<Cell<Option<MutableState<ChipFrame>>>> = Rc::new(Cell::new(None));
    let capture = Rc::clone(&slot);
    let initial = steps[0];
    let mut shell = AppShell::new_with_size(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let state = rememberMutableStateOf(|| initial);
            capture.set(Some(state));
            let frame = state.get();
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.08, 0.10, 0.14, 1.0)),
                BoxSpec::default(),
                move || {
                    Row(
                        Modifier::empty().width(frame.row_width),
                        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
                        move || {
                            let mut chip = Modifier::empty().weight(frame.weight);
                            if frame.show_background {
                                chip = chip.background(Color(0.22, 0.48, 0.86, 1.0));
                            }
                            chip = chip.rounded_corners(6.0);
                            if force_general {
                                chip = chip.padding(0.0);
                            }
                            Text(frame.text, chip, TextStyle::default());
                            Text(
                                "tail",
                                Modifier::empty()
                                    .weight(1.0)
                                    .background(Color(0.20, 0.25, 0.34, 1.0))
                                    .rounded_corners(4.0),
                                TextStyle::default(),
                            );
                            Box(
                                Modifier::empty()
                                    .size(Size::new(14.0, 14.0))
                                    .background(Color(0.92, 0.72, 0.24, 1.0)),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                },
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    shell.update();
    let state = slot.take().expect("chip frame state");
    let mut frames = Vec::with_capacity(steps.len());
    for &step in steps {
        state.set(step);
        shell.update();
        shell.update();
        let captured = shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("captured chip frame");
        frames.push(captured.pixels);
    }
    frames
}

#[test]
fn weighted_rounded_text_chip_pixels_match_general_chain() {
    let steps = [
        ChipFrame {
            row_width: 240.0,
            text: "alpha beta",
            weight: 1.0,
            show_background: true,
        },
        ChipFrame {
            row_width: 120.0,
            text: "alpha beta",
            weight: 1.0,
            show_background: true,
        },
        ChipFrame {
            row_width: 220.0,
            text: "longer chip label",
            weight: 1.0,
            show_background: true,
        },
        ChipFrame {
            row_width: 220.0,
            text: "longer chip label",
            weight: 2.5,
            show_background: true,
        },
        ChipFrame {
            row_width: 220.0,
            text: "longer chip label",
            weight: 2.5,
            show_background: false,
        },
    ];
    let short_frames = render_sequence(false, &steps);
    let general_frames = render_sequence(true, &steps);
    for (idx, (short_px, general_px)) in short_frames.iter().zip(&general_frames).enumerate() {
        assert_eq!(
            short_px, general_px,
            "rendered RGBA pixel mismatch at step {idx}"
        );
    }
}
