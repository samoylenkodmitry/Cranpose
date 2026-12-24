// A record that pushes again passes over the children that hold still. The
// picture of a host that redraws the changed areas alone stays the picture
// drawn from nothing: while a line beside still tiles changes, while a layer
// above the tiles changes what they inherit, while a neighbour that overlaps
// a tile changes, and when a scroll brings into view a tile that moved to
// where the clip of the column cuts it away or one that lay there from the
// start.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, CompositingStrategy, GraphicsLayer, Modifier, Row, RowSpec,
    ScrollState, Text, TextStyle,
};
use cranpose_ui_graphics::{Color, ColorFilter};

#[path = "support/kept_frames.rs"]
mod kept_frames;

use kept_frames::KeptFrames;

const WIDTH: u32 = 220;
const HEIGHT: u32 = 200;
const STEPS: u32 = 16;
const TILE_COLORS: [Color; 3] = [
    Color::from_rgb_u8(40, 97, 238),
    Color::from_rgb_u8(90, 97, 238),
    Color::from_rgb_u8(140, 97, 238),
];

type Step = Rc<RefCell<Option<MutableState<u32>>>>;

thread_local! {
    static SCROLL: Cell<Option<ScrollState>> = const { Cell::new(None) };
}

// A tile that never changes: a box, a box inside it and a label.
#[composable]
fn Tile(index: usize) {
    Box(
        Modifier::empty()
            .width(44.0)
            .height(28.0)
            .background(TILE_COLORS[index])
            .rounded_corners(6.0),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(24.0, 6.0)
                    .width(26.0)
                    .height(16.0)
                    .background(Color::from_rgb_u8(247, 37, 133)),
                BoxSpec::default(),
                || {},
            );
            Text(format!("T{index}"), Modifier::empty(), TextStyle::default());
        },
    );
}

#[composable]
fn StillRow(rows: usize) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for _ in 0..rows {
            Row(
                Modifier::empty().padding(2.0),
                RowSpec::default(),
                move || {
                    for index in 0..3 {
                        Tile(index);
                    }
                },
            );
        }
    });
}

#[composable]
fn Clock(step: MutableState<u32>) {
    let n = step.value();
    Text(
        format!("{}", n * n * 7),
        Modifier::empty(),
        TextStyle::default(),
    );
}

#[composable]
fn ChangingTile(step: MutableState<u32>) {
    let n = step.value() / 3;
    Box(
        Modifier::empty()
            .width(20.0 + (n % 4) as f32 * 9.0)
            .height(12.0 + (n % 2) as f32 * 7.0)
            .background(Color::from_rgb_u8(76, 201, (n * 40 % 255) as u8)),
        BoxSpec::default(),
        || {},
    );
}

// Still tiles between a clock and a tile that changes at each third step; at
// each fifth a line joins above them and moves what the scene holds of them.
fn clock_and_tiles(step: MutableState<u32>) {
    Clock(step);
    if step.value() % 5 == 4 {
        Text("One more", Modifier::empty(), TextStyle::default());
    }
    StillRow(2);
    ChangingTile(step);
    StillRow(1);
}

#[composable]
fn Tiles(captured: Step) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    Column(
        Modifier::empty().fill_max_size().padding(4.0),
        ColumnSpec::default(),
        move || clock_and_tiles(step),
    );
}

// Still tiles under a layer that `above` makes of the step. The tiles never
// compose again, so what changes for them comes from the layer alone.
fn inherited(captured: &Step, above: impl Fn(MutableState<u32>) -> Modifier + 'static) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    Column(
        Modifier::empty().padding(6.0).then(above(step)),
        ColumnSpec::default(),
        move || {
            Clock(step);
            StillRow(3);
        },
    );
}

fn under_a_layer(captured: &Step, layer: impl Fn(u32) -> GraphicsLayer + Copy + 'static) {
    inherited(captured, move |step| {
        Modifier::empty()
            .width(100.0)
            .height(90.0)
            .graphics_layer(move || layer(step.value()))
    });
}

#[composable]
fn UnderAClip(captured: Step) {
    inherited(&captured, |step| {
        let n = step.value();
        Modifier::empty()
            .width(150.0 - (n % 4) as f32 * 23.0)
            .height(130.0 - (n % 3) as f32 * 31.0)
            .clip_to_bounds()
    });
}

#[composable]
fn UnderAClippingLayer(captured: Step) {
    under_a_layer(&captured, |n| GraphicsLayer {
        clip: n % 2 == 1,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn UnderATranslation(captured: Step) {
    under_a_layer(&captured, |n| GraphicsLayer {
        translation_x: (n % 5) as f32 * 4.75,
        translation_y: (n % 3) as f32 * 2.0,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn UnderAnAlpha(captured: Step) {
    under_a_layer(&captured, |n| GraphicsLayer {
        alpha: 1.0 - (n % 4) as f32 * 0.25,
        compositing_strategy: CompositingStrategy::ModulateAlpha,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn UnderAColorFilter(captured: Step) {
    under_a_layer(&captured, |n| GraphicsLayer {
        color_filter: (n % 3 > 0)
            .then(|| ColorFilter::tint(Color::from_rgb_u8((n * 60 % 255) as u8, 160, 40))),
        ..GraphicsLayer::default()
    });
}

// A layer that scales its content, turns it into a picture of its own and
// lets it go again.
#[composable]
fn UnderAChangingLayer(captured: Step) {
    under_a_layer(&captured, |n| GraphicsLayer {
        scale_x: if n % 4 == 1 { 0.8 } else { 1.0 },
        scale_y: if n % 4 == 1 { 1.1 } else { 1.0 },
        rotation_z: if n % 4 == 2 { 9.0 } else { 0.0 },
        compositing_strategy: if n % 4 == 3 {
            CompositingStrategy::Offscreen
        } else {
            CompositingStrategy::Auto
        },
        ..GraphicsLayer::default()
    });
}

#[composable]
fn Patch(step: MutableState<u32>, x: f32, salt: u32) {
    let n = step.value() + salt;
    Box(
        Modifier::empty()
            .offset(x + (n % 4) as f32 * 6.0, 10.0)
            .width(40.0)
            .height(30.0)
            .background(Color(0.2, (n % 7) as f32 / 7.0, 0.9, 0.6)),
        BoxSpec::default(),
        || {},
    );
}

// Still tiles over a patch that changes and under another one. A mark beneath
// them comes and goes, which moves no tile.
#[composable]
fn Overlapping(captured: Step) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            Clock(step);
            Patch(step, 10.0, 0);
            if step.value() % 4 == 1 {
                Box(
                    Modifier::empty()
                        .offset(30.0, 20.0)
                        .width(70.0)
                        .height(26.0)
                        .background(Color(0.1, 0.6, 0.3, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            }
            StillRow(2);
            Patch(step, 60.0, 3);
        },
    );
}

// A tile that clips: the scene holds no item of it while the clip of the
// column above it cuts it away.
#[composable]
fn ClippedTile(index: usize) {
    Box(
        Modifier::empty().width(60.0).height(24.0).clip_to_bounds(),
        BoxSpec::default(),
        move || Tile(index),
    );
}

// A column of `content` that scrolls behind a clip.
fn scrolled(captured: &Step, content: impl Fn(MutableState<u32>) + 'static) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
    SCROLL.with(|slot| slot.set(Some(scroll)));
    Column(
        Modifier::empty()
            .width(180.0)
            .height(70.0)
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || content(step),
    );
}

// A box in the column whose last tile moves to where the clip cuts it away,
// while the column itself does not change.
#[composable]
fn MovedOutsideOfAScroll(captured: Step) {
    scrolled(&captured, |step| {
        StillRow(1);
        Box(
            Modifier::empty().width(120.0).height(160.0),
            BoxSpec::default(),
            move || {
                Tile(0);
                Box(
                    Modifier::empty()
                        .width(60.0)
                        .height(24.0)
                        .graphics_layer(move || GraphicsLayer {
                            translation_y: if step.value() == 0 { 0.0 } else { 80.0 },
                            clip: true,
                            ..GraphicsLayer::default()
                        }),
                    BoxSpec::default(),
                    || Tile(1),
                );
            },
        );
    });
}

// Tiles that the clip cuts away under rows that show. The last one leaves,
// after which the column pushes again and keeps the others.
#[composable]
fn ShrinkingScroll(captured: Step) {
    scrolled(&captured, |step| {
        StillRow(3);
        ClippedTile(0);
        ClippedTile(1);
        if step.value() == 0 {
            ClippedTile(2);
        }
    });
}

fn shell(scale: f32, scene: fn(Step)) -> (AppShell<PixelsRenderer>, Step) {
    let captured: Step = Rc::default();
    let content = Rc::clone(&captured);
    let shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || scene(Rc::clone(&content)),
        (WIDTH, HEIGHT),
        (WIDTH as f32 / scale, HEIGHT as f32 / scale),
        scale,
    );
    (shell, captured)
}

fn kept_frames_match_full_redraws(scene: fn(Step)) {
    for scale in [1.0, 1.35] {
        let (mut shell, captured) = shell(scale, scene);
        KeptFrames::new((WIDTH, HEIGHT), scale).check(&mut shell, (STEPS, 1), |step| {
            (*captured.borrow())
                .expect("the composition remembered the step")
                .set(step);
        });
    }
}

#[test]
fn still_tiles_beside_a_clock_keep_their_picture() {
    kept_frames_match_full_redraws(Tiles);
}

#[test]
fn still_tiles_take_a_clip_that_changes_above_them() {
    kept_frames_match_full_redraws(UnderAClip);
    kept_frames_match_full_redraws(UnderAClippingLayer);
}

#[test]
fn still_tiles_take_a_translation_that_changes_above_them() {
    kept_frames_match_full_redraws(UnderATranslation);
}

#[test]
fn still_tiles_take_an_alpha_that_changes_above_them() {
    kept_frames_match_full_redraws(UnderAnAlpha);
}

#[test]
fn still_tiles_take_a_color_filter_that_changes_above_them() {
    kept_frames_match_full_redraws(UnderAColorFilter);
}

#[test]
fn still_tiles_take_a_layer_that_changes_above_them() {
    kept_frames_match_full_redraws(UnderAChangingLayer);
}

#[test]
fn a_still_tile_shows_the_changes_of_its_neighbours_under_and_over_it() {
    kept_frames_match_full_redraws(Overlapping);
}

// Checks the kept frame after each step, which scrolls the column of `scene`
// by 12 pixels or, when `changes` says so, changes the step alone.
fn kept_frames_match_while_scrolling(scene: fn(Step), changes: impl Fn(u32) -> bool) {
    let (mut shell, captured) = shell(1.0, scene);
    shell.update();
    let scroll = SCROLL
        .with(Cell::get)
        .expect("the column composed its scroll state");
    KeptFrames::new((WIDTH, HEIGHT), 1.0).check(&mut shell, (10, 1), |step| {
        if changes(step) {
            (*captured.borrow())
                .expect("the composition remembered the step")
                .set(step);
        } else {
            scroll.dispatch_raw_delta(12.0);
        }
    });
}

#[test]
fn a_tile_that_moved_outside_of_the_clip_shows_once_it_scrolls_into_view() {
    kept_frames_match_while_scrolling(MovedOutsideOfAScroll, |step| step == 1);
}

#[test]
fn tiles_outside_of_the_clip_show_once_they_scroll_into_view_after_the_last_one_left() {
    kept_frames_match_while_scrolling(ShrinkingScroll, |step| step == 1);
}
