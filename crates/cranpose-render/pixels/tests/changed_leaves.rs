// A leaf whose text or box changes alone draws again without the children
// beside it. The picture of a host that redraws the changed areas alone stays
// the picture drawn from nothing, whatever mix of changes the updates make:
// labels take other texts, other decorations and none, boxes take another
// colour, records between them change, labels come and go before and after a
// changed one, and the column that holds them moves, clips, fades, turns and
// scrolls. A host that takes only every second or third update gets the
// changes of all of them at once.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, GraphicsLayer, Modifier, ScrollState, Text, TextStyle,
    rememberScrollState,
};
use cranpose_ui_graphics::Color;

#[path = "support/kept_frames.rs"]
mod kept_frames;

use kept_frames::KeptFrames;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 260;
const LABELS: u32 = 9;

type Step = Rc<RefCell<Option<MutableState<u32>>>>;

// A number of `step` and `salt` that looks random.
fn mixed(step: u32, salt: u32) -> u32 {
    let mut n = step.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    n ^= n >> 15;
    n = n.wrapping_mul(0x2C1B_3C6D);
    n ^ (n >> 13)
}

// What the thing `salt` shows at `step`: a number that holds until a step of
// its own changes it, one in `every`.
fn shown(step: u32, salt: u32, every: u32) -> u32 {
    let changed = (1..=step).rev().find(|&s| mixed(s, salt) % every == 0);
    mixed(changed.unwrap_or(0), salt ^ 0x5A5A)
}

fn style(n: u32) -> TextStyle {
    let mut style = TextStyle::default();
    style.span_style.background = (n % 5 == 0).then_some(Color::from_rgb_u8(230, 210, 90));
    style.span_style.color = Some(Color::from_rgb_u8((n % 200) as u8, 40, 120));
    style
}

// A label of a fixed size, which stays in its place whatever it shows.
#[composable]
fn Label(index: u32, step: MutableState<u32>) {
    let n = shown(step.value(), index, 4);
    let text = match n % 6 {
        0 => String::new(),
        1 => "a text wider than its label".to_string(),
        2 => "two\nlines".to_string(),
        _ => format!("{}", n % 1000),
    };
    Text(
        text,
        Modifier::empty().width(70.0).height(15.0),
        style(n / 6),
    );
}

// A label as large as its text, which moves the ones after it.
#[composable]
fn FreeLabel(step: MutableState<u32>) {
    let n = shown(step.value(), 77, 7);
    let text = if n % 3 == 0 { "one\nmore" } else { "one" };
    Text(text, Modifier::empty(), TextStyle::default());
}

#[composable]
fn Patch(step: MutableState<u32>) {
    let n = shown(step.value(), 88, 5);
    Box(
        Modifier::empty()
            .width(50.0)
            .height(9.0)
            .background(Color::from_rgb_u8(40, (n % 250) as u8, 160)),
        BoxSpec::default(),
        || {},
    );
}

// A tile with a child in a layer of its own, which overlaps the label above.
#[composable]
fn Tile(index: u32, step: MutableState<u32>) {
    let n = shown(step.value(), 100 + index, 5);
    Box(
        Modifier::empty()
            .offset(30.0, -4.0)
            .width(44.0)
            .height(12.0)
            .background(Color::from_rgb_u8(90, 200, (n % 250) as u8))
            .rounded_corners(4.0),
        BoxSpec::default(),
        move || {
            Text(
                format!("t{}", n % 30),
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}

fn labels(step: MutableState<u32>) {
    let now = step.value();
    for index in 0..LABELS {
        if shown(now, 200 + index, 16) % 4 > 0 {
            Label(index, step);
        }
        match index % 4 {
            0 => Tile(index, step),
            1 => Patch(step),
            2 => FreeLabel(step),
            _ => {}
        }
    }
}

fn column(captured: &Step, modifier: impl Fn(MutableState<u32>) -> Modifier + 'static) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    Column(
        Modifier::empty().padding(5.0).then(modifier(step)),
        ColumnSpec::default(),
        move || labels(step),
    );
}

#[composable]
fn Still(captured: Step) {
    column(&captured, |_| Modifier::empty());
}

#[composable]
fn Padded(captured: Step) {
    column(&captured, |step| {
        Modifier::empty().padding((shown(step.value(), 1, 9) % 7) as f32)
    });
}

#[composable]
fn Clipped(captured: Step) {
    column(&captured, |step| {
        let n = shown(step.value(), 2, 9);
        Modifier::empty()
            .width(60.0)
            .height(90.0 + (n % 60) as f32)
            .clip_to_bounds()
    });
}

fn layered(captured: &Step, layer: impl Fn(u32) -> GraphicsLayer + Copy + 'static) {
    column(captured, move |step| {
        Modifier::empty().graphics_layer(move || layer(shown(step.value(), 3, 9)))
    });
}

#[composable]
fn Moved(captured: Step) {
    layered(&captured, |n| GraphicsLayer {
        translation_x: (n % 9) as f32 * 1.75,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn Faded(captured: Step) {
    layered(&captured, |n| GraphicsLayer {
        alpha: 1.0 - (n % 3) as f32 * 0.3,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn Turned(captured: Step) {
    layered(&captured, |n| GraphicsLayer {
        rotation_z: (n % 3) as f32 * 7.0,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn Scrolled(captured: Step) {
    let scroll: ScrollState = rememberScrollState(0);
    column(&captured, move |step| {
        let now = step.value();
        if now % 3 == 2 {
            scroll.dispatch_raw_delta((mixed(now, 4) % 30) as f32 - 12.0);
        }
        Modifier::empty()
            .height(120.0)
            .vertical_scroll(scroll, false)
    });
}

fn kept_frames_match_full_redraws(scene: fn(Step)) {
    for (scale, every) in [(1.0, 1), (1.35, 1), (1.0, 2), (1.0, 3)] {
        let captured: Step = Rc::default();
        let content = Rc::clone(&captured);
        let mut shell = AppShell::new_with_size_and_density(
            PixelsRenderer::new(),
            location_key(file!(), line!(), column!()),
            move || scene(Rc::clone(&content)),
            (WIDTH, HEIGHT),
            (WIDTH as f32 / scale, HEIGHT as f32 / scale),
            scale,
        );
        KeptFrames::new((WIDTH, HEIGHT), scale).check(&mut shell, (90, every), |step| {
            (*captured.borrow())
                .expect("the composition remembered the step")
                .set(step);
        });
    }
}

#[test]
fn labels_that_change_among_still_ones_match_a_full_redraw() {
    kept_frames_match_full_redraws(Still);
}

#[test]
fn labels_that_change_under_a_padding_or_a_clip_match_a_full_redraw() {
    kept_frames_match_full_redraws(Padded);
    kept_frames_match_full_redraws(Clipped);
}

#[test]
fn labels_that_change_under_a_layer_match_a_full_redraw() {
    kept_frames_match_full_redraws(Moved);
    kept_frames_match_full_redraws(Faded);
    kept_frames_match_full_redraws(Turned);
}

#[test]
fn labels_that_change_in_a_scrolled_column_match_a_full_redraw() {
    kept_frames_match_full_redraws(Scrolled);
}
