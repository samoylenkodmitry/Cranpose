use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_ui::{
    Color, LinearArrangement, Modifier, RenderEffect, composable,
    widgets::{Box, BoxSpec, LazyColumn, LazyColumnSpec},
};
use cranpose_ui_graphics::{
    CompositingStrategy, GradientBlurDirection, GradientBlurLevels, GradientBlurProfile,
    GraphicsLayer, LiquidGlassRect, LiquidGlassSpec, TileMode, gradient_blur_effect,
    liquid_glass_effect,
};

use crate::support;

const FRAME_WIDTH: u32 = 640;
const FRAME_HEIGHT: u32 = 640;

fn chain_glass_effect(rect_width: f32, rect_height: f32, tint: Color) -> RenderEffect {
    let optical = liquid_glass_effect(
        &LiquidGlassRect {
            left: 0.0,
            top: 0.0,
            width: rect_width,
            height: rect_height,
            tint_color: tint,
        },
        &LiquidGlassSpec {
            corner_radius: 14.0,
            blur_radius: 0.0,
            ..LiquidGlassSpec::default()
        },
        rect_width,
        rect_height,
    );
    RenderEffect::blur_with_edge_treatment(18.0, TileMode::Mirror).then(optical)
}

#[composable]
fn ScrollRow(index: usize) {
    let fill = match index % 4 {
        0 => Color(0.85, 0.25, 0.25, 1.0),
        1 => Color(0.20, 0.55, 0.90, 1.0),
        2 => Color(0.25, 0.75, 0.40, 1.0),
        _ => Color(0.90, 0.75, 0.20, 1.0),
    };
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(72.0)
            .background(fill)
            .rounded_corners(12.0),
        BoxSpec::new(),
        || {},
    );
}

#[composable]
fn ShadowedScrollRow(index: usize) {
    let fill = match index % 4 {
        0 => Color(0.85, 0.25, 0.25, 1.0),
        1 => Color(0.20, 0.55, 0.90, 1.0),
        2 => Color(0.25, 0.75, 0.40, 1.0),
        _ => Color(0.90, 0.75, 0.20, 1.0),
    };
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(72.0)
            .background(fill)
            .rounded_corners(12.0)
            .shadow(4.0),
        BoxSpec::new(),
        || {},
    );
}

#[composable]
fn FixedGlassScene(
    list_state: LazyListState,
    glass_count: usize,
    overlap: bool,
    shadowed_rows: bool,
) {
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(Color(0.05, 0.06, 0.08, 1.0)),
        BoxSpec::new(),
        move || {
            LazyColumn(
                Modifier::empty().fill_max_size(),
                list_state,
                LazyColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(10.0)),
                move |scope| {
                    if shadowed_rows {
                        scope.items(
                            LazyItems::new(60).key(|i: usize| i as u64),
                            ShadowedScrollRow,
                        );
                    } else {
                        scope.items(LazyItems::new(60).key(|i: usize| i as u64), ScrollRow);
                    }
                },
            );
            for index in 0..glass_count {
                let (x, y) = if overlap {
                    (40.0 + index as f32 * 60.0, 40.0 + index as f32 * 30.0)
                } else {
                    (24.0, 24.0 + index as f32 * 120.0)
                };
                let tint = if index == 0 {
                    Color(0.9, 0.05, 0.05, 0.65)
                } else {
                    Color(0.9, 0.9, 0.95, 0.10)
                };
                Box(
                    Modifier::empty()
                        .offset(x, y)
                        .width(220.0)
                        .height(88.0)
                        .rounded_corners(14.0)
                        .shadow(8.0)
                        .backdrop_effect(chain_glass_effect(220.0, 88.0, tint))
                        .padding(12.0),
                    BoxSpec::new(),
                    move || {
                        Box(
                            Modifier::empty()
                                .width(90.0)
                                .height(16.0)
                                .background(Color(1.0, 1.0, 1.0, 0.8))
                                .rounded_corners(8.0),
                            BoxSpec::new(),
                            || {},
                        );
                    },
                );
            }
        },
    );
}

struct Harness {
    shell: AppShell<cranpose_render_wgpu::WgpuRenderer>,
    list_state: Rc<RefCell<Option<LazyListState>>>,
}

impl Harness {
    fn new(
        renderer: cranpose_render_wgpu::WgpuRenderer,
        glass_count: usize,
        overlap: bool,
        shadowed_rows: bool,
    ) -> Self {
        let root_key = location_key(file!(), line!(), column!());
        let list_state: Rc<RefCell<Option<LazyListState>>> = Rc::new(RefCell::new(None));
        let list_state_for_app = Rc::clone(&list_state);
        let mut shell = AppShell::new(renderer, root_key, move || {
            let state = rememberLazyListState();
            *list_state_for_app.borrow_mut() = Some(state);
            FixedGlassScene(state, glass_count, overlap, shadowed_rows);
        });
        shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
        shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
        shell.update();
        Self { shell, list_state }
    }

    fn frame(&mut self, scroll_delta: f32) -> cranpose_render_wgpu::RenderStatsSnapshot {
        if scroll_delta != 0.0 {
            let state = self
                .list_state
                .borrow()
                .as_ref()
                .copied()
                .expect("list state captured");
            self.shell
                .debug_enter_app_context(|| state.dispatch_scroll_delta(scroll_delta));
        }
        self.shell.update();
        self.shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("frame capture should succeed");
        self.shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats")
    }

    fn captured_frame(&mut self, scroll_delta: f32) -> cranpose_render_wgpu::CapturedFrame {
        if scroll_delta != 0.0 {
            let state = self
                .list_state
                .borrow()
                .as_ref()
                .copied()
                .expect("list state captured");
            self.shell
                .debug_enter_app_context(|| state.dispatch_scroll_delta(scroll_delta));
        }
        self.shell.update();
        self.shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("frame capture should succeed")
    }
}

const WARMUP_FRAMES: usize = 4;
const MEASURED_FRAMES: usize = 6;

fn scrolled_pass_counts(glass_count: usize) -> Vec<(u32, u32)> {
    scrolled_pass_counts_with_rows(glass_count, false)
}

/// The (pass, copy) counts of the measured scrolled frames.
fn scrolled_pass_counts_with_rows(glass_count: usize, shadowed_rows: bool) -> Vec<(u32, u32)> {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let mut harness = Harness::new(renderer, glass_count, false, shadowed_rows);
    for _ in 0..WARMUP_FRAMES {
        harness.frame(-12.0);
    }
    (0..MEASURED_FRAMES)
        .map(|_| {
            let stats = harness.frame(-12.0);
            (stats.pass_count, stats.copy_count)
        })
        .collect()
}

/// The frame's page drawn in two strata: up to the stage's lowest glass, and
/// the rest after the stage resolved.
const FRAME_PASSES: u32 = 2;
// One resolve stage: the blur pass pair shared by every blurred glass in the
// stage. In-bounds blurred stages sample the page directly without copying
// into a capture atlas.
const STAGE_PASSES: u32 = 2;

#[test]
fn every_fixed_glass_shares_one_capture_atlas_and_one_blur_pair() {
    let single = scrolled_pass_counts(1);
    let triple = scrolled_pass_counts(3);
    let single_steady = *single.last().expect("single-glass passes");
    let triple_steady = *triple.last().expect("triple-glass passes");
    assert!(
        single.iter().all(|counts| *counts == single_steady),
        "single-glass scrolled frames must encode a steady pass count: {single:?}"
    );
    assert!(
        triple.iter().all(|counts| *counts == triple_steady),
        "triple-glass scrolled frames must encode a steady pass count: {triple:?}"
    );
    assert_eq!(
        single_steady,
        (FRAME_PASSES + STAGE_PASSES, 0),
        "one in-bounds blurred fixed glass reads the page straight into the blur pair with no \
         copy: single={single:?}"
    );
    assert_eq!(
        triple_steady, single_steady,
        "extra in-bounds blurred fixed glasses join the same stage and read the page straight \
         into the shared blur pair with no capture atlas pass; their shader tails draw in the \
         frame's final pass: single={single:?} triple={triple:?}"
    );
}

#[test]
fn a_shadowed_list_under_glass_adds_no_pass_per_row_shadow() {
    let plain = scrolled_pass_counts_with_rows(1, false);
    let shadowed = scrolled_pass_counts_with_rows(1, true);
    let plain_steady = *plain.last().expect("plain passes");
    let shadowed_steady = *shadowed.iter().min().expect("shadowed passes");
    assert_eq!(
        shadowed_steady, plain_steady,
        "cached row shadows composite inside the final pass; a frame that caches a newly \
         scrolled-in shadow may pay its source and blur passes, but a frame with every shadow \
         cached must cost the same as the unshadowed list: plain={plain:?} shadowed={shadowed:?}"
    );
}

#[test]
fn a_glass_elements_own_content_stays_legible_on_a_scrolled_frame() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let mut harness = Harness::new(renderer, 1, false, false);
    for _ in 0..WARMUP_FRAMES {
        harness.frame(-12.0);
    }
    let frame = harness.captured_frame(-12.0);

    let pixel = |x: u32, y: u32| {
        let offset = ((y * frame.width + x) * 4) as usize;
        [
            frame.pixels[offset],
            frame.pixels[offset + 1],
            frame.pixels[offset + 2],
        ]
    };
    let mut legible = 0usize;
    let mut total = 0usize;
    for y in 40..48u32 {
        for x in 44..118u32 {
            total += 1;
            let [r, g, b] = pixel(x, y);
            if r.min(g).min(b) > 170 {
                legible += 1;
            }
        }
    }
    assert!(
        legible * 10 >= total * 8,
        "the glass pill must render on top of the optical tail: only \
         {legible}/{total} sampled pixels are pill-bright"
    );
}

#[test]
fn an_overlapping_capture_still_sees_the_glass_below_it() {
    let overlap_pixels = {
        let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
        let mut harness = Harness::new(renderer, 2, true, false);
        for _ in 0..WARMUP_FRAMES {
            harness.frame(-12.0);
        }
        harness.captured_frame(-12.0)
    };
    let solo_pixels = {
        let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
        let mut harness = Harness::new(renderer, 1, true, false);
        for _ in 0..WARMUP_FRAMES {
            harness.frame(-12.0);
        }
        harness.captured_frame(-12.0)
    };

    let sample_rect = (110u32, 80u32, 60u32, 30u32);
    let pixel = |frame: &cranpose_render_wgpu::CapturedFrame, x: u32, y: u32| {
        let offset = ((y * frame.width + x) * 4) as usize;
        [
            frame.pixels[offset],
            frame.pixels[offset + 1],
            frame.pixels[offset + 2],
            frame.pixels[offset + 3],
        ]
    };
    let mut differing = 0usize;
    let mut total = 0usize;
    for y in sample_rect.1..sample_rect.1 + sample_rect.3 {
        for x in sample_rect.0..sample_rect.0 + sample_rect.2 {
            let overlap_px = pixel(&overlap_pixels, x, y);
            let solo_px = pixel(&solo_pixels, x, y);
            total += 1;
            let delta = overlap_px
                .iter()
                .zip(solo_px.iter())
                .map(|(a, b)| a.abs_diff(*b) as usize)
                .sum::<usize>();
            if delta > 12 {
                differing += 1;
            }
        }
    }
    assert!(
        differing * 5 >= total,
        "the upper glass must refract the red glass below it: only \
         {differing}/{total} sampled pixels differ from the red-less scene"
    );
}

#[composable]
fn DeferredContentUnderGlass(overlap: bool, span_both: bool, strategy: CompositingStrategy) {
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(Color(0.05, 0.06, 0.08, 1.0)),
        BoxSpec::new(),
        move || {
            Box(
                Modifier::empty()
                    .offset(24.0, 24.0)
                    .width(220.0)
                    .height(88.0)
                    .rounded_corners(14.0)
                    .backdrop_effect(chain_glass_effect(220.0, 88.0, Color(0.9, 0.9, 0.95, 0.1))),
                BoxSpec::new(),
                || {},
            );
            Box(
                Modifier::empty()
                    .offset(40.0, if span_both { 80.0 } else { 200.0 })
                    .width(200.0)
                    .height(if span_both { 180.0 } else { 60.0 })
                    .graphics_layer_value(GraphicsLayer {
                        compositing_strategy: strategy,
                        ..GraphicsLayer::default()
                    })
                    .background(Color(1.0, 0.0, 0.0, 1.0)),
                BoxSpec::new(),
                || {},
            );
            if span_both {
                Box(
                    Modifier::empty()
                        .offset(100.0, 140.0)
                        .width(80.0)
                        .height(20.0)
                        .background(Color::GREEN),
                    BoxSpec::new(),
                    || {},
                );
            }
            let y = if overlap { 210.0 } else { 400.0 };
            Box(
                Modifier::empty()
                    .offset(60.0, y)
                    .width(160.0)
                    .height(40.0)
                    .rounded_corners(10.0)
                    .backdrop_effect(chain_glass_effect(160.0, 40.0, Color(0.9, 0.9, 0.95, 0.1))),
                BoxSpec::new(),
                || {},
            );
        },
    );
}

fn deferred_frame(
    overlap: bool,
    span_both: bool,
    strategy: CompositingStrategy,
) -> (cranpose_render_wgpu::CapturedFrame, u32) {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || {
        DeferredContentUnderGlass(overlap, span_both, strategy);
    });
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("frame capture should succeed");
    let passes = shell
        .renderer()
        .last_frame_stats()
        .expect("frame stats")
        .pass_count;
    (frame, passes)
}

#[test]
fn a_direct_draw_between_two_glasses_is_captured_by_the_glass_that_covers_it() {
    let (frame, _) = deferred_frame(true, false, CompositingStrategy::Auto);
    let pixel = |x: usize, y: usize| {
        let index = (y * FRAME_WIDTH as usize + x) * 4;
        [
            frame.pixels[index],
            frame.pixels[index + 1],
            frame.pixels[index + 2],
        ]
    };
    let under_glass = pixel(140, 230);
    let beside_glass = pixel(40 + 8, 205);
    assert!(
        beside_glass[0] > 200 && beside_glass[1] < 40,
        "the red box draws where nothing covers it: {beside_glass:?}"
    );
    assert!(
        under_glass[0] > 120 && under_glass[0] > under_glass[1] + 60,
        "the glass covering the red box must have captured it after it was drawn, not the \
         empty page beneath: {under_glass:?}"
    );
}

#[test]
fn a_draw_spanning_two_glasses_stays_above_the_first_and_below_the_second() {
    for strategy in [CompositingStrategy::Auto, CompositingStrategy::Offscreen] {
        let (frame, _) = deferred_frame(true, true, strategy);
        let pixel = |x: usize, y: usize| {
            let index = (y * FRAME_WIDTH as usize + x) * 4;
            &frame.pixels[index..index + 4]
        };
        assert_eq!(
            pixel(140, 94),
            [255, 0, 0, 255],
            "the rectangle must cover the first glass without being captured beneath it"
        );
        assert_eq!(
            pixel(140, 150),
            [0, 255, 0, 255],
            "the later draw outside both glasses must stay above the spanning rectangle"
        );
        let under_glass = pixel(140, 230);
        assert!(
            under_glass[0] > 120 && under_glass[0] > under_glass[1] + 60,
            "the second glass must capture the rectangle beneath it: {under_glass:?}"
        );
    }
}

#[test]
fn a_capture_never_splits_the_frames_final_pass() {
    let (_, overlapping_passes) = deferred_frame(true, false, CompositingStrategy::Auto);
    let (_, disjoint_passes) = deferred_frame(false, false, CompositingStrategy::Auto);
    assert_eq!(
        overlapping_passes, disjoint_passes,
        "a draw under a later glass is on the page before that glass copies it, so whether a \
         draw lies under a later glass changes what the copy holds, never how many passes the \
         frame encodes: disjoint {disjoint_passes} vs overlapping {overlapping_passes}"
    );
}

#[composable]
fn ShadowedGlassAfterAnotherGlass() {
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(Color(0.92, 0.92, 0.94, 1.0)),
        BoxSpec::new(),
        || {
            Box(
                Modifier::empty()
                    .offset(60.0, 20.0)
                    .width(200.0)
                    .height(40.0)
                    .rounded_corners(12.0)
                    .backdrop_effect(chain_glass_effect(200.0, 40.0, Color(1.0, 1.0, 1.0, 0.05))),
                BoxSpec::new(),
                || {},
            );
            Box(
                Modifier::empty()
                    .offset(60.0, 120.0)
                    .width(200.0)
                    .height(90.0)
                    .rounded_corners(16.0)
                    .drop_shadow(
                        cranpose_ui::LayerShape::Rounded(cranpose_ui::RoundedCornerShape::uniform(
                            16.0,
                        )),
                        |scope| {
                            scope.radius = 24.0;
                            scope.offset.y = 12.0;
                            scope.color = Color(0.0, 0.0, 0.0, 0.9);
                        },
                    )
                    .backdrop_effect(chain_glass_effect(200.0, 90.0, Color(1.0, 1.0, 1.0, 0.05))),
                BoxSpec::new(),
                || {},
            );
        },
    );
}

#[test]
fn a_glass_captures_its_own_drop_shadow_when_that_shadow_is_all_that_is_pending() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, ShadowedGlassAfterAnotherGlass);
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("frame capture should succeed");
    let luma = |x: usize, y: usize| {
        let index = (y * FRAME_WIDTH as usize + x) * 4;
        (u32::from(frame.pixels[index])
            + u32::from(frame.pixels[index + 1])
            + u32::from(frame.pixels[index + 2]))
            / 3
    };
    let bottom_inside = luma(160, 204);
    let top_inside = luma(160, 126);
    assert!(
        top_inside > bottom_inside + 20,
        "the second glass must read its own shadow off the page below it while the first \
         glass already consumed everything else pending: top {top_inside} vs bottom \
         {bottom_inside}"
    );
}

const SHADOWED_CARD_COUNT: usize = 3;
const SHADOWED_CARD_PITCH: f32 = 160.0;
const SHADOWED_CARD_TOP: f32 = 40.0;
const SHADOWED_CARD_HEIGHT: f32 = 100.0;

#[derive(Clone, Copy, PartialEq)]
enum ColumnShadow {
    None {
        bg: Color,
    },
    Clear {
        radius: f32,
        offset_y: f32,
        bg: Color,
    },
}

#[composable]
fn ShadowedGlassColumn(shadow: ColumnShadow, scroll: f32) {
    let background = match shadow {
        ColumnShadow::None { bg } | ColumnShadow::Clear { bg, .. } => bg,
    };
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(background),
        BoxSpec::new(),
        move || {
            for index in 0..SHADOWED_CARD_COUNT {
                let y = SHADOWED_CARD_TOP + index as f32 * SHADOWED_CARD_PITCH - scroll;
                let modifier = Modifier::empty()
                    .offset(60.0, y)
                    .width(220.0)
                    .height(SHADOWED_CARD_HEIGHT)
                    .rounded_corners(16.0);
                let modifier = match shadow {
                    ColumnShadow::Clear {
                        radius, offset_y, ..
                    } => modifier.drop_shadow(
                        cranpose_ui::LayerShape::Rounded(cranpose_ui::RoundedCornerShape::uniform(
                            16.0,
                        )),
                        move |scope| {
                            scope.radius = radius;
                            scope.offset.y = offset_y;
                            scope.color = Color(0.0, 0.0, 0.0, 0.9);
                        },
                    ),
                    ColumnShadow::None { .. } => modifier,
                };
                Box(
                    modifier.backdrop_effect(chain_glass_effect(
                        220.0,
                        SHADOWED_CARD_HEIGHT,
                        Color(1.0, 1.0, 1.0, 0.05),
                    )),
                    BoxSpec::new(),
                    || {},
                );
            }
        },
    );
}

fn scrolled_column_frame(
    shadow_for_step: impl Fn(f32) -> ColumnShadow + 'static,
    drive_state: ColumnDrive,
) -> (
    cranpose_render_wgpu::CapturedFrame,
    cranpose_render_wgpu::RenderStatsSnapshot,
) {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let root_key = location_key(file!(), line!(), column!());
    let cell = Rc::new(std::cell::Cell::new(0.0f32));
    let cell_for_app = Rc::clone(&cell);
    let reactive = Rc::new(RefCell::new(None));
    let reactive_for_app = Rc::clone(&reactive);
    let mut shell = AppShell::new(renderer, root_key, move || {
        let offset = match drive_state {
            ColumnDrive::Cell => cell_for_app.get(),
            ColumnDrive::Reactive => {
                let state =
                    cranpose_core::remember(|| cranpose_core::mutableStateOf(0.0f32)).with(|s| *s);
                *reactive_for_app.borrow_mut() = Some(state);
                state.get()
            }
        };
        ShadowedGlassColumn(shadow_for_step(offset), offset);
    });
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    let mut stats = None;
    let mut frame = None;
    for step in 0..WARMUP_FRAMES + 1 {
        let offset = step as f32 * 2.0;
        match drive_state {
            ColumnDrive::Cell => cell.set(offset),
            ColumnDrive::Reactive => {
                if let Some(state) = *reactive.borrow() {
                    shell.debug_enter_app_context(|| state.set(offset));
                }
            }
        }
        shell.update();
        frame = Some(
            shell
                .renderer()
                .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
                .expect("frame capture should succeed"),
        );
        stats = shell.renderer().last_frame_stats();
    }
    (
        frame.expect("a frame was captured"),
        stats.expect("frame stats"),
    )
}

#[derive(Clone, Copy)]
enum ColumnDrive {
    Cell,
    Reactive,
}

#[test]
fn drop_shadows_under_a_column_of_glass_cards_ride_the_frames_final_pass() {
    let bg = Color(0.92, 0.92, 0.94, 1.0);
    let (plain, plain_stats) =
        scrolled_column_frame(move |_| ColumnShadow::None { bg }, ColumnDrive::Cell);
    let (shadowed, shadowed_stats) = scrolled_column_frame(
        move |_| ColumnShadow::Clear {
            radius: 24.0,
            offset_y: 12.0,
            bg,
        },
        ColumnDrive::Cell,
    );
    let (plain_passes, shadowed_passes) = (plain_stats.pass_count, shadowed_stats.pass_count);
    let luma = |frame: &cranpose_render_wgpu::CapturedFrame, x: usize, y: usize| {
        let index = (y * FRAME_WIDTH as usize + x) * 4;
        (u32::from(frame.pixels[index])
            + u32::from(frame.pixels[index + 1])
            + u32::from(frame.pixels[index + 2]))
            / 3
    };
    let scroll = WARMUP_FRAMES as f32 * 2.0;
    for index in 0..SHADOWED_CARD_COUNT {
        let below = (SHADOWED_CARD_TOP + index as f32 * SHADOWED_CARD_PITCH + SHADOWED_CARD_HEIGHT
            - scroll) as usize
            + 6;
        let plain_luma = luma(&plain, 170, below);
        let shadowed_luma = luma(&shadowed, 170, below);
        assert!(
            shadowed_luma + 20 < plain_luma,
            "card {index} must cast its shadow onto the page: shadowed {shadowed_luma} vs plain \
             {plain_luma}"
        );
    }
    assert_eq!(
        shadowed_passes, plain_passes,
        "a cached drop shadow is a composite drawn inside the frame's final pass, not a draw \
         that splits the pass before every card"
    );
}

#[test]
fn overlapping_shadow_tail_splits_and_skips_capture_atlas() {
    let bg_at = |scroll: f32| Color(0.84 + scroll * 0.005, 0.88, 0.94, 1.0);
    let (plain, _) = scrolled_column_frame(
        move |scroll| ColumnShadow::None { bg: bg_at(scroll) },
        ColumnDrive::Reactive,
    );
    let (shadowed, stats) = scrolled_column_frame(
        move |scroll| ColumnShadow::Clear {
            radius: 36.0,
            offset_y: 8.0,
            bg: bg_at(scroll),
        },
        ColumnDrive::Reactive,
    );
    assert!(
        stats.blur_passes >= 1,
        "overlapping shadow test must execute the backdrop blur stage: {stats:?}"
    );
    assert_eq!(
        (
            stats.pass_count,
            stats.copy_count,
            stats.capture_fixup_passes
        ),
        (FRAME_PASSES + STAGE_PASSES, 0, 0),
        "splitting a drop shadow along the earlier glass card's capture edge must keep the stage \
         reading directly from the page without a capture atlas pass or fix-up: {stats:?}"
    );
    let lip_y = 40 + 160 - WARMUP_FRAMES * 2 - 14;
    let index = (lip_y * FRAME_WIDTH as usize + 170) * 4;
    let plain_luma = (u32::from(plain.pixels[index])
        + u32::from(plain.pixels[index + 1])
        + u32::from(plain.pixels[index + 2]))
        / 3;
    let shadowed_luma = (u32::from(shadowed.pixels[index])
        + u32::from(shadowed.pixels[index + 1])
        + u32::from(shadowed.pixels[index + 2]))
        / 3;
    assert!(
        shadowed_luma + 10 < plain_luma,
        "the deferred shadow lip above the split line must still darken the final frame: \
         shadowed {shadowed_luma} vs plain {plain_luma}"
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpreadBoxes {
    None,
    Apart,
    UnderGlass,
}

#[composable]
fn SpreadContentUnderGlass(boxes: SpreadBoxes) {
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(Color(0.05, 0.06, 0.08, 1.0)),
        BoxSpec::new(),
        move || {
            Box(
                Modifier::empty()
                    .offset(24.0, 24.0)
                    .width(220.0)
                    .height(60.0)
                    .rounded_corners(14.0)
                    .backdrop_effect(chain_glass_effect(220.0, 60.0, Color(0.9, 0.9, 0.95, 0.1))),
                BoxSpec::new(),
                || {},
            );
            if boxes != SpreadBoxes::None {
                let right_x = if boxes == SpreadBoxes::UnderGlass {
                    260.0
                } else {
                    440.0
                };
                Box(
                    Modifier::empty()
                        .offset(40.0, 200.0)
                        .width(160.0)
                        .height(60.0)
                        .background(Color(1.0, 0.0, 0.0, 1.0)),
                    BoxSpec::new(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .offset(right_x, 200.0)
                        .width(160.0)
                        .height(60.0)
                        .background(Color(0.0, 0.0, 1.0, 1.0)),
                    BoxSpec::new(),
                    || {},
                );
            }
            Box(
                Modifier::empty()
                    .offset(250.0, 210.0)
                    .width(140.0)
                    .height(40.0)
                    .rounded_corners(10.0)
                    .backdrop_effect(chain_glass_effect(140.0, 40.0, Color(0.9, 0.9, 0.95, 0.1))),
                BoxSpec::new(),
                || {},
            );
        },
    );
}

fn spread_frame(boxes: SpreadBoxes) -> (cranpose_render_wgpu::CapturedFrame, u32) {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || SpreadContentUnderGlass(boxes));
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("frame capture should succeed");
    let passes = shell
        .renderer()
        .last_frame_stats()
        .expect("frame stats")
        .pass_count;
    (frame, passes)
}

#[test]
fn a_glass_between_two_direct_draws_it_does_not_cover_leaves_them_in_the_final_pass() {
    let (_, bare_passes) = spread_frame(SpreadBoxes::None);
    let (_, apart_passes) = spread_frame(SpreadBoxes::Apart);
    assert_eq!(
        apart_passes, bare_passes,
        "a capture depends on the draws it reads, not on the bounding box of everything the \
         run has walked so far"
    );
}

#[test]
fn a_glass_over_one_of_two_direct_draws_still_captures_it() {
    let (frame, _) = spread_frame(SpreadBoxes::UnderGlass);
    let pixel = |x: usize, y: usize| {
        let index = (y * FRAME_WIDTH as usize + x) * 4;
        [
            frame.pixels[index],
            frame.pixels[index + 1],
            frame.pixels[index + 2],
        ]
    };
    let under_glass = pixel(320, 230);
    assert!(
        under_glass[2] > 120 && under_glass[2] > under_glass[0] + 60,
        "the glass over the blue box must read it after it was drawn: {under_glass:?}"
    );
}

fn gradient_blur_band_frame(
    transparent: bool,
    levels: GradientBlurLevels,
) -> (
    cranpose_render_wgpu::CapturedFrame,
    cranpose_render_wgpu::RenderStatsSnapshot,
) {
    let (_lock, mut renderer) = support::headless_renderer_parts().expect("headless renderer");
    renderer.set_transparent_background(transparent);
    let profile = GradientBlurProfile {
        ramp_start: 0.25,
        ramp_end: 1.0,
        levels,
    };
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || {
        let base = Modifier::empty()
            .fill_max_size()
            .background(Color(0.92, 0.94, 0.98, 1.0));
        Box(base, BoxSpec::new(), move || {
            for (x, y, w, h, color) in [
                (60.0, 24.0, 240.0, 140.0, Color(0.14, 0.36, 0.78, 1.0)),
                (320.0, 56.0, 220.0, 120.0, Color(0.86, 0.28, 0.22, 1.0)),
            ] {
                let m = Modifier::empty()
                    .offset(x, y)
                    .width(w)
                    .height(h)
                    .background(color);
                Box(m, BoxSpec::new(), || {});
            }
            let effect =
                gradient_blur_effect(24.0, 0.0, GradientBlurDirection::TopToBottom, profile);
            let band = Modifier::empty()
                .offset(40.0, 40.0)
                .width(560.0)
                .height(160.0)
                .backdrop_effect(effect);
            Box(band, BoxSpec::new(), || {});
        });
    });
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("capture");
    let stats = shell.renderer().last_frame_stats().expect("frame stats");
    (frame, stats)
}

#[test]
fn in_bounds_gradient_blur_over_opaque_page_skips_capture_copy_and_keeps_bytes() {
    for (label, levels) in [
        ("sharp-and-half", GradientBlurLevels::SharpAndHalf),
        ("sharp-and-wide", GradientBlurLevels::SharpAndWide),
        ("gaussian", GradientBlurLevels::Gaussian),
    ] {
        let (direct, direct_stats) = gradient_blur_band_frame(false, levels);
        let (atlas, atlas_stats) = gradient_blur_band_frame(true, levels);
        assert_eq!(
            (direct_stats.copy_count, direct_stats.capture_fixup_passes),
            (0, 0),
            "{label}: opaque target-blended gradient blur must skip capture copy: {direct_stats:?}"
        );
        assert!(direct_stats.substrates >= 1, "{label}: {direct_stats:?}");
        assert!(
            atlas_stats.copy_count >= 1,
            "{label}: transparent base must keep capture atlas path: {atlas_stats:?}"
        );
        // Hardware premultiplied alpha blending matches shader `mix()` bit for bit on Metal float
        // tile blends; fixed-function 8-bit UNORM blend units can round by 1 LSB.
        let tolerance = u8::from(!cfg!(target_os = "macos"));
        support::assert_bytes_within(label, FRAME_WIDTH, &direct.pixels, &atlas.pixels, tolerance);
    }
}
