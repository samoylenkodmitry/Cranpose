// A picture a host keeps while a column scrolls under it, in whole and in
// fractional pixels, draws the frames a full redraw draws, whether the
// scroll is all that changes, or a row inside the column, or a node outside
// it changes with it, or the host takes the picture every few updates.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, NodeId, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_common::graph::{
    DrawPrimitiveNode, IsolationReasons, LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase,
    ProjectiveTransform, RenderNode, TextPrimitiveNode,
};
use cranpose_render_pixels::{PixelsRenderer, Scene, draw_scene};
use cranpose_ui::{
    Axis, BasicText, Box, BoxSpec, Column, ColumnSpec, CompositingStrategy, GraphicsLayer,
    ImageBitmap, Modifier, Row, RowSpec, ScrollState, ScrollableState, Spacer, Text, TextStyle,
    text::{ParagraphStyle, Shadow, SpanStyle, TextMotion, TextOverflow},
};
use cranpose_ui_graphics::{Color, DrawPrimitive, ImageSampling, Point, Rect, Size};

#[path = "support/kept_frames.rs"]
mod kept_frames;

use kept_frames::KeptFrames;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 160;
const ROWS: usize = 24;
const ROW_HEIGHT: f32 = 32.0;
const VIEWPORT_HEIGHT: f32 = 96.0;

type Step = Rc<RefCell<Option<MutableState<u32>>>>;

thread_local! {
    static SCROLL: Cell<Option<ScrollState>> = const { Cell::new(None) };
}

// What changes with the step besides the scroll.
#[derive(Clone, Copy, PartialEq)]
enum Besides {
    Nothing,
    // A count in a row inside the column.
    ARowInside,
    // A mark drawn before the column, whose count of items changes.
    ANodeOutside,
    // A row whose label is too long for its width and is cut there.
    AClippedText,
    // The column's height, which cuts the rows, grows and shrinks.
    AResizedViewport,
    // A row whose label glows past its own box.
    AGlowingText,
}

fn glow_style() -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            shadow: Some(Shadow {
                color: Color::WHITE,
                offset: Point::new(90.0, 0.0),
                blur_radius: 12.0,
            }),
            ..Default::default()
        },
        // A text with a shadow lies between pixels while it scrolls, unless
        // its style holds it on whole ones, where the column moves as one.
        paragraph_style: ParagraphStyle {
            text_motion: Some(TextMotion::Static),
            ..Default::default()
        },
    }
}

#[composable]
fn Rows(step: MutableState<u32>, besides: Besides) {
    let count = match besides {
        Besides::ARowInside => step.value(),
        _ => 0,
    };
    for row in 0..ROWS {
        let shade = row as f32 / ROWS as f32;
        Row(
            Modifier::empty()
                .fill_max_width()
                .height(ROW_HEIGHT)
                .padding_vertical(1.0)
                .background(Color(0.2 + shade * 0.5, 0.3, 0.9 - shade * 0.5, 1.0))
                .rounded_corners(4.0)
                .padding_horizontal(4.0),
            RowSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .width(10.0)
                        .height(10.0)
                        .background(Color(1.0 - shade, 0.8, 0.2, 1.0))
                        .rounded_corners(5.0),
                    BoxSpec::default(),
                    || {},
                );
                if let (Besides::AClippedText, 5) = (besides, row) {
                    BasicText(
                        "A label too long to fit the width it has",
                        Modifier::empty().width(50.0),
                        TextStyle::default(),
                        TextOverflow::Clip,
                        false,
                        1,
                        1,
                    );
                } else {
                    let style = match (besides, row) {
                        (Besides::AGlowingText, 1) => glow_style(),
                        _ => TextStyle::default(),
                    };
                    Text(format!("Row {row}"), Modifier::empty(), style);
                }
                if let (Besides::ARowInside, 7) = (besides, row) {
                    Text(format!("{count}"), Modifier::empty(), TextStyle::default());
                }
            },
        );
    }
}

// A mark before the column in the draw order: the boxes it holds come and go
// with the step, so the scene's items after it move.
#[composable]
fn Mark(step: MutableState<u32>) {
    let boxes = 1 + step.value() % 3;
    Box(
        Modifier::empty()
            .offset(150.0, 4.0)
            .width(40.0)
            .height(20.0),
        BoxSpec::default(),
        move || {
            for index in 0..boxes {
                Box(
                    Modifier::empty()
                        .offset(index as f32 * 12.0, 2.0)
                        .width(10.0)
                        .height(6.0 + index as f32 * 4.0)
                        .background(Color(0.9, 0.3, 0.2 + index as f32 * 0.2, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

#[composable]
fn Scrolled(captured: Step, besides: Besides) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
    SCROLL.with(|slot| slot.set(Some(scroll)));
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            if besides == Besides::ANodeOutside {
                Mark(step);
            }
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.05, 0.06, 0.1, 1.0))
                    .padding(8.0),
                ColumnSpec::default(),
                move || {
                    Text("Title", Modifier::empty(), TextStyle::default());
                    let height = match besides {
                        Besides::AResizedViewport => {
                            VIEWPORT_HEIGHT + (step.value() % 4) as f32 * 10.0
                        }
                        _ => VIEWPORT_HEIGHT,
                    };
                    Column(
                        Modifier::empty()
                            .fill_max_width()
                            .height(height)
                            .vertical_scroll(scroll, false),
                        ColumnSpec::default(),
                        move || Rows(step, besides),
                    );
                },
            );
        },
    );
}

fn shell(scale: f32, besides: Besides) -> (AppShell<PixelsRenderer>, Step) {
    let captured: Step = Rc::default();
    let content = Rc::clone(&captured);
    let shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || Scrolled(Rc::clone(&content), besides),
        (WIDTH, HEIGHT),
        (WIDTH as f32 / scale, HEIGHT as f32 / scale),
        scale,
    );
    (shell, captured)
}

// Scrolls the column by `deltas`, one step each, and checks the kept frame
// after each `every`-th update against a full redraw.
fn kept_frames_match_full_redraws(scale: f32, besides: Besides, deltas: &[f32], every: u32) {
    let (mut shell, captured) = shell(scale, besides);
    shell.update();
    let scroll = SCROLL
        .with(Cell::get)
        .expect("the column composed its scroll state");
    let steps = u32::try_from(deltas.len() + 1).expect("a few steps");
    KeptFrames::new((WIDTH, HEIGHT), scale).check(&mut shell, (steps, every), |step| {
        scroll.dispatch_raw_delta(deltas[step as usize - 1]);
        (*captured.borrow())
            .expect("the composition remembered the step")
            .set(step);
    });
}

// Steps that move the content by less than a pixel, by whole pixels, by
// fractions that cross a pixel, down far enough to bring rows that lay below
// the viewport into it, and back up.
const STEPS: [f32; 20] = [
    0.4, 0.4, 0.4, 1.0, 2.0, 0.7, 3.3, 0.25, 0.25, 0.25, 0.25, -1.3, -0.4, 5.5, -9.0, 0.6, 40.0,
    35.5, 27.0, -80.0,
];

#[test]
fn a_column_that_only_scrolls_keeps_its_frames() {
    kept_frames_match_full_redraws(1.0, Besides::Nothing, &STEPS, 1);
}

#[test]
fn a_column_whose_row_changes_while_it_scrolls_keeps_its_frames() {
    kept_frames_match_full_redraws(1.0, Besides::ARowInside, &STEPS, 1);
}

#[test]
fn a_mark_before_a_scrolling_column_changes_its_items_and_the_column_keeps_its_frames() {
    kept_frames_match_full_redraws(1.0, Besides::ANodeOutside, &STEPS, 1);
}

#[test]
fn a_column_with_a_clipped_text_keeps_its_frames_while_it_scrolls() {
    kept_frames_match_full_redraws(1.0, Besides::AClippedText, &STEPS, 1);
}

#[test]
fn a_glow_comes_into_sight_before_its_text() {
    // The row and its glow leave the viewport and come back by small steps.
    let deltas = [90.0, -4.0, -4.0, -4.0, -4.0, -4.0, -4.0, -4.0, -40.0];
    kept_frames_match_full_redraws(1.0, Besides::AGlowingText, &deltas, 1);
}

#[test]
fn a_column_resized_while_it_scrolls_keeps_its_frames() {
    kept_frames_match_full_redraws(1.0, Besides::AResizedViewport, &STEPS, 1);
}

#[test]
fn a_host_that_takes_every_third_picture_keeps_its_frames_while_a_column_scrolls() {
    kept_frames_match_full_redraws(1.0, Besides::Nothing, &STEPS, 3);
    kept_frames_match_full_redraws(1.0, Besides::ARowInside, &STEPS, 3);
}

#[test]
fn a_column_scrolls_at_other_densities_and_keeps_its_frames() {
    kept_frames_match_full_redraws(2.0, Besides::Nothing, &STEPS, 1);
    kept_frames_match_full_redraws(1.5, Besides::ARowInside, &STEPS, 1);
}

fn checker_bitmap(side: u32) -> ImageBitmap {
    let pixels = (0..side * side)
        .flat_map(|i| {
            let shade = if ((i % side) + (i / side)).is_multiple_of(2) {
                245
            } else {
                25
            };
            [shade, shade, shade, 255]
        })
        .collect();
    ImageBitmap::from_rgba8(side, side, pixels).expect("checker image")
}

fn render_rgba(shell: &mut AppShell<PixelsRenderer>, width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0u8; (width * height * 4) as usize];
    shell.primary().with_renderer(|renderer| {
        renderer.draw_scaled(&mut out, width, height, 1.0);
    });
    out
}

fn row_band(pixels: &[u8], frame_width: u32, top: u32, rows: u32) -> &[u8] {
    let stride = (frame_width * 4) as usize;
    &pixels[top as usize * stride..(top + rows) as usize * stride]
}

#[composable]
fn FractionalOffscreenContent(
    image: ImageBitmap,
    left_offset: f32,
    top_offset: f32,
    draw_calls: Rc<Cell<u32>>,
) {
    Box(
        Modifier::empty()
            .size_points(WIDTH as f32, 140.0)
            .graphics_layer_block(|layer| {
                layer.compositing_strategy = CompositingStrategy::Offscreen;
            })
            .background(Color(0.92, 0.94, 0.98, 1.0)),
        BoxSpec::default(),
        move || {
            let image = image.clone();
            let draw_calls = Rc::clone(&draw_calls);
            Text(
                "Fractional sample",
                Modifier::empty()
                    .size_points(180.0, 48.0)
                    .graphics_layer_block(move |layer| {
                        layer.translation_x = left_offset;
                        layer.translation_y = top_offset + 0.5;
                    })
                    .draw_behind(move |scope| {
                        draw_calls.set(draw_calls.get() + 1);
                        scope.draw_image(image.clone());
                    }),
                TextStyle::default(),
            );
        },
    );
}

fn has_non_background_pixel(pixels: &[u8], background: [u8; 4]) -> bool {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| *pixel != background)
}

struct ScrollShellHarness {
    shell: AppShell<PixelsRenderer>,
    scroll: Rc<RefCell<Option<ScrollState>>>,
    draw_calls: Rc<Cell<u32>>,
}

fn vertical_scroll_shell(content: impl Fn(Rc<Cell<u32>>) + Clone + 'static) -> ScrollShellHarness {
    let scroll_cell: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_for_app = Rc::clone(&scroll_cell);
    let draw_calls = Rc::new(Cell::new(0));
    let draw_calls_for_app = Rc::clone(&draw_calls);
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_for_app.borrow_mut() = Some(scroll);
            let draw_calls = Rc::clone(&draw_calls_for_app);
            let content = content.clone();
            Column(
                Modifier::empty()
                    .size_points(WIDTH as f32, HEIGHT as f32)
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                move || {
                    content(Rc::clone(&draw_calls));
                    Spacer(Modifier::empty().height(HEIGHT as f32 * 2.0));
                },
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    shell.update();
    ScrollShellHarness {
        shell,
        scroll: scroll_cell,
        draw_calls,
    }
}

fn fractional_offscreen_scroll_shell(image: ImageBitmap) -> ScrollShellHarness {
    vertical_scroll_shell(move |draw_calls| {
        FractionalOffscreenContent(image.clone(), 10.5, 60.0, draw_calls);
    })
}

fn fractional_offscreen_scrollable_reference(
    image: ImageBitmap,
    left_offset: f32,
    top_offset: f32,
) -> AppShell<PixelsRenderer> {
    let draw_calls = Rc::new(Cell::new(0));
    let mut reference = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let state =
                cranpose_core::remember(|| ScrollableState::new(|delta| delta)).with(Clone::clone);
            let image = image.clone();
            let draw_calls = Rc::clone(&draw_calls);
            Column(
                Modifier::empty()
                    .size_points(WIDTH as f32, HEIGHT as f32)
                    .scrollable(Axis::Vertical, state),
                ColumnSpec::default(),
                move || {
                    FractionalOffscreenContent(
                        image.clone(),
                        left_offset,
                        top_offset,
                        Rc::clone(&draw_calls),
                    );
                },
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    reference.update();
    reference
}

#[test]
fn fractional_offscreen_image_and_text_scroll_keeps_pixels_and_draws() {
    let image = checker_bitmap(24);
    let ScrollShellHarness {
        mut shell,
        scroll: scroll_cell,
        draw_calls,
    } = fractional_offscreen_scroll_shell(image.clone());
    let before = render_rgba(&mut shell, WIDTH, HEIGHT);
    assert_eq!(
        draw_calls.get(),
        1,
        "initial frame records the descendant draw once"
    );

    shell.set_cursor_at_time(WIDTH as f32 * 0.5, 130.0, Some(0));
    shell.pointer_pressed_at_time(Some(0));
    shell.set_cursor_at_time(WIDTH as f32 * 0.5, 100.0, Some(16));
    shell.update();
    let scroll_state = scroll_cell.borrow().expect("scroll state");
    let scroll = scroll_state.value();
    assert!(
        scroll > 0.0 && (scroll - scroll.round()).abs() < 1e-3,
        "drag must scroll by a positive whole pixel amount, got {scroll}"
    );
    assert_eq!(
        draw_calls.get(),
        1,
        "starting a scroll must update inherited motion in place without redrawing retained children"
    );
    let shift = whole_pixel_u32(scroll.round());
    let during = render_rgba(&mut shell, WIDTH, HEIGHT);

    let before_strip = row_band(&before, WIDTH, 56, 76);
    let during_strip = row_band(&during, WIDTH, 56 - shift, 76);
    assert!(
        has_non_background_pixel(before_strip, [235, 240, 250, 255]),
        "cropped strip must contain the fractional image and text"
    );

    // Reference: active non-translated scrollable motion at the exact same shifted vertical offset.
    let mut reference = fractional_offscreen_scrollable_reference(image, 10.5, 60.0 - shift as f32);
    let settled_ref = render_rgba(&mut reference, WIDTH, HEIGHT);
    let settled_ref_strip = row_band(&settled_ref, WIDTH, 56 - shift, 76);
    assert_eq!(
        before_strip, settled_ref_strip,
        "pixels settled offscreen fractional content must match the settled reference pixel by pixel"
    );

    reference.set_cursor_at_time(WIDTH as f32 * 0.5, 130.0, Some(0));
    reference.pointer_pressed_at_time(Some(0));
    reference.set_cursor_at_time(WIDTH as f32 * 0.5, 100.0, Some(16));
    reference.update();
    let expected = render_rgba(&mut reference, WIDTH, HEIGHT);
    let expected_strip = row_band(&expected, WIDTH, 56 - shift, 76);
    assert_eq!(
        during_strip, expected_strip,
        "pixels scrolling offscreen fractional content must match active non-translated motion pixel by pixel"
    );

    shell.pointer_released_at_time(Some(100));
    let mut time_ns = 16_000_000u64;
    for _ in 0..120 {
        shell.update_at_frame_time_nanos(time_ns);
        time_ns += 16_000_000;
        if !scroll_state.is_scroll_in_progress() {
            break;
        }
    }
    assert!(
        !scroll_state.is_scroll_in_progress(),
        "scroll must settle after pointer release"
    );
    assert_eq!(
        draw_calls.get(),
        1,
        "stopping a scroll must update inherited motion in place without redrawing retained children"
    );
    let final_shift = whole_pixel_u32(scroll_state.value().round());
    let settled_after = render_rgba(&mut shell, WIDTH, HEIGHT);
    let settled_after_strip = row_band(&settled_after, WIDTH, 56 - final_shift, 76);
    assert_eq!(
        settled_after_strip, before_strip,
        "pixels offscreen fractional content must snap back identically once scroll settles"
    );
}

#[test]
fn scroll_stop_keeps_nested_animated_offscreen_child_unsnapped() {
    let image = checker_bitmap(24);
    let inner_cell: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let inner_for_app = Rc::clone(&inner_cell);
    let image_for_app = image.clone();
    let ScrollShellHarness {
        mut shell,
        scroll: outer_cell,
        draw_calls,
    } = vertical_scroll_shell(move |draw_calls| {
        let inner = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
        *inner_for_app.borrow_mut() = Some(inner);
        let image = image_for_app.clone();
        Row(
            Modifier::empty()
                .size_points(WIDTH as f32, 140.0)
                .horizontal_scroll(inner, false),
            RowSpec::default(),
            move || {
                FractionalOffscreenContent(image.clone(), 10.5, 60.0, Rc::clone(&draw_calls));
                Spacer(Modifier::empty().width(WIDTH as f32 * 2.0));
            },
        );
    });
    let outer = outer_cell.borrow().expect("outer scroll");
    let inner = inner_cell.borrow().expect("inner scroll");

    shell.set_cursor_at_time(WIDTH as f32 * 0.5, 130.0, Some(0));
    shell.pointer_pressed_at_time(Some(0));
    shell.set_cursor_at_time(WIDTH as f32 * 0.5, 100.0, Some(16));
    shell.update();
    assert!(outer.is_scroll_in_progress());
    inner.animate_scroll_to(24.0);
    shell.update_at_frame_time_nanos(16_000_000);
    assert!(inner.is_scroll_in_progress());

    shell.pointer_released_at_time(Some(100));
    shell.update_at_frame_time_nanos(32_000_000);
    let mut time_ns = 48_000_000u64;
    while outer.is_scroll_in_progress() && inner.is_scroll_in_progress() && time_ns < 500_000_000 {
        shell.update_at_frame_time_nanos(time_ns);
        time_ns += 16_000_000;
    }
    assert!(
        !outer.is_scroll_in_progress() && inner.is_scroll_in_progress(),
        "outer scroll must settle while the nested scroll stays active"
    );
    assert_eq!(
        draw_calls.get(),
        1,
        "stopping the outer scroll must keep the nested animated child's retained draws"
    );

    let outer_shift = outer.value();
    let inner_shift = inner.value();
    let actual = render_rgba(&mut shell, WIDTH, HEIGHT);
    let mut reference =
        fractional_offscreen_scrollable_reference(image, 10.5 - inner_shift, 60.0 - outer_shift);
    reference.set_cursor_at_time(WIDTH as f32 * 0.5, 130.0, Some(0));
    reference.pointer_pressed_at_time(Some(0));
    reference.set_cursor_at_time(WIDTH as f32 * 0.5, 100.0, Some(16));
    reference.update();
    let expected = render_rgba(&mut reference, WIDTH, HEIGHT);
    let top = whole_pixel_u32((56.0 - outer_shift).max(0.0).floor());
    // The reference moves the content of the box and not the box, so it lacks the
    // columns that the scrolled box leaves at the right edge.
    let covered = whole_pixel_u32((WIDTH as f32 - inner_shift).floor()) as usize * 4;
    let covered_rows = |pixels: &[u8]| -> Vec<u8> {
        row_band(pixels, WIDTH, top, 76)
            .as_chunks::<{ WIDTH as usize * 4 }>()
            .0
            .iter()
            .flat_map(|row| row[..covered].iter().copied())
            .collect()
    };
    assert_eq!(
        covered_rows(&actual),
        covered_rows(&expected),
        "stopping an outer scroll must leave an independently animated descendant un-snapped"
    );
}

fn whole_pixel_u32(value: f32) -> u32 {
    (0u16..=1024)
        .find(|&n| (f32::from(n) - value).abs() < 0.5)
        .map_or_else(
            || panic!("expected whole pixel in 0..=1024, got {value}"),
            u32::from,
        )
}

fn fractional_offscreen_draw_and_text_root(
    image: ImageBitmap,
    translated: bool,
    animated: bool,
) -> LayerNode {
    let text_style = TextStyle::default();
    let text = cranpose_ui::text::shared_plain_annotated_string("Snap");
    let prepared =
        cranpose_ui::text::prepare_text_layout(&text, &text_style, Default::default(), None);
    let leaf = LayerNode {
        node_id: Some(NodeId(3)),
        size: Size::new(80.0, 40.0),
        transform_to_parent: ProjectiveTransform::translation(10.5, 12.5),
        motion_context_animated: animated,
        children: vec![
            RenderNode::Primitive(PrimitiveEntry {
                phase: PrimitivePhase::BeforeChildren,
                node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
                    primitive: DrawPrimitive::Image {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 16.0,
                            height: 16.0,
                        },
                        image,
                        alpha: 1.0,
                        color_filter: None,
                        sampling: ImageSampling::Linear,
                        src_rect: None,
                    },
                    clip: None,
                })),
            }),
            RenderNode::Primitive(PrimitiveEntry {
                phase: PrimitivePhase::BeforeChildren,
                node: PrimitiveNode::Text(Box::new(TextPrimitiveNode::new(
                    cranpose_render_common::graph::TextPrimitiveSpec {
                        node_id: NodeId(3),
                        rect: Rect {
                            x: 20.0,
                            y: 2.0,
                            width: 56.0,
                            height: 24.0,
                        },
                        render_text: prepared.render_text(),
                        layout: prepared.layout.clone(),
                        text_style: cranpose_ui::text::SharedTextStyle::new(text_style),
                        font_size: 14.0,
                        clip: None,
                        paint: Default::default(),
                    },
                ))),
            }),
        ],
        ..Default::default()
    };
    let offscreen = LayerNode {
        node_id: Some(NodeId(2)),
        size: Size::new(120.0, 80.0),
        graphics_layer: GraphicsLayer {
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        }
        .into(),
        isolation: IsolationReasons {
            explicit_offscreen: true,
            ..IsolationReasons::default()
        },
        motion_context_animated: animated,
        children: vec![RenderNode::Layer(Box::new(leaf))],
        ..Default::default()
    };
    LayerNode {
        node_id: Some(NodeId(1)),
        size: Size::new(120.0, 80.0),
        translated_content_context: translated,
        motion_context_animated: animated,
        children: vec![RenderNode::Layer(Box::new(offscreen))],
        ..Default::default()
    }
}

#[test]
fn fractional_offscreen_draw_and_text_stops_snapping_when_scroll_moves() {
    let app_context = cranpose_ui::AppContext::new();
    let image = checker_bitmap(16);
    let render = |translated: bool, animated: bool| {
        let mut pixels = vec![0u8; (120 * 80 * 4) as usize];
        app_context.enter(|| {
            let root = fractional_offscreen_draw_and_text_root(image.clone(), translated, animated);
            let mut scene = Scene::new();
            scene.describe(&root);
            draw_scene(&mut pixels, 120, 80, &scene);
        });
        pixels
    };

    let before = render(true, false);
    let during = render(true, true);
    let expected = render(false, true);
    assert_ne!(
        before, during,
        "pixels resets translated inheritance on offscreen layers, so scroll motion must disable rigid snapping"
    );
    assert_eq!(
        during, expected,
        "pixels active scroll under a translated parent must match non-translated motion pixel by pixel"
    );
}
