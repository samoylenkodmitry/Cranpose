use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use cranpose_core::{
    Composition, Key, MemoryApplier, MutableState, location_key, rememberMutableStateOf,
};
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_ui::{
    Alignment, AppContext, Box, BoxSpec, Column, ColumnSpec, Density, HeadlessRenderer,
    HorizontalAlignment, LayoutBox, LayoutDirection, LayoutEngine, LayoutTree, LazyColumn,
    LazyColumnSpec, LinearArrangement, Modifier, ProvideLayoutDirection, RenderOp, Row, RowSpec,
    Size, Text, TextStyle, VerticalAlignment, composable,
    density::ProvideDensity,
    lazy_prefetch_pass_cost, set_idle_prefetch_passes, set_lazy_prefetch_clock,
    text::{SpanStyle, TextUnit},
    widgets::{FlowRow, FlowSpec},
};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

thread_local! {
    static TEST_CLOCK_NOW: Cell<Option<Instant>> = const { Cell::new(None) };
    static TEST_CLOCK_CALLS: Cell<usize> = const { Cell::new(0) };
    static TEST_CLOCK_STEP: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

fn counting_clock() -> Instant {
    TEST_CLOCK_CALLS.with(|calls| calls.set(calls.get() + 1));
    TEST_CLOCK_NOW.with(|now| {
        let current = now.get().unwrap_or_else(Instant::now);
        let step = TEST_CLOCK_STEP.with(Cell::get);
        let next = current + step;
        now.set(Some(next));
        current
    })
}

struct IdlePrefetchReset;

impl Drop for IdlePrefetchReset {
    fn drop(&mut self) {
        set_idle_prefetch_passes(false);
    }
}

fn rect(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

fn find_text<'a>(node: &'a LayoutBox, text: &str) -> Option<&'a LayoutBox> {
    if node.node_data.modifier_slices().text_content().as_deref() == Some(text) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_text(child, text))
}

fn text_top(container: &LayoutBox, text: &str) -> f32 {
    let node = find_text(container, text).expect("text in layout");
    let content = node
        .node_data
        .modifier_slices()
        .text_content_rect(Size::new(node.rect.width, node.rect.height));
    node.rect.y + content.y - container.rect.y
}

fn mono_style(size_sp: f32) -> TextStyle {
    let mut style = TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(size_sp),
            ..Default::default()
        },
        ..Default::default()
    };
    style.paragraph_style.line_height = TextUnit::Em(1.6);
    style
}

#[test]
fn small_row_with_mixed_weights_and_rtl_places_and_aligns_children() {
    let build = |direction: LayoutDirection| {
        let mut composition = cranpose_ui::run_test_composition(move || {
            ProvideLayoutDirection(direction, || {
                Row(
                    Modifier::empty().size_points(200.0, 60.0),
                    RowSpec::default().horizontal_arrangement(LinearArrangement::spaced_by(10.0)),
                    || {
                        Box(
                            Modifier::empty()
                                .size_points(20.0, 10.0)
                                .content_description("fixed_a"),
                            BoxSpec::default(),
                            || {},
                        );
                        Box(
                            Modifier::empty()
                                .weight(1.0)
                                .height(10.0)
                                .content_description("weighted_b"),
                            BoxSpec::default(),
                            || {},
                        );
                        Box(
                            Modifier::empty()
                                .weight(2.0)
                                .height(14.0)
                                .alignInRow(VerticalAlignment::Bottom)
                                .content_description("weighted_c"),
                            BoxSpec::default(),
                            || {},
                        );
                        Box(
                            Modifier::empty()
                                .size_points(30.0, 12.0)
                                .alignInRow(VerticalAlignment::CenterVertically)
                                .content_description("fixed_d"),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            });
        });
        layout_composition(&mut composition, Size::new(200.0, 60.0))
    };

    let ltr = build(LayoutDirection::Ltr);
    assert_eq!(
        rect(&ltr, "fixed_a"),
        (0.0, 0.0, 20.0, 10.0),
        "LTR fixed_a starts at left"
    );
    assert_eq!(
        rect(&ltr, "weighted_b"),
        (30.0, 0.0, 40.0, 10.0),
        "LTR weighted_b gets 1/3 of remaining 120px"
    );
    assert_eq!(
        rect(&ltr, "weighted_c"),
        (80.0, 46.0, 80.0, 14.0),
        "LTR weighted_c gets 2/3 of remaining 120px and aligns to bottom"
    );
    assert_eq!(
        rect(&ltr, "fixed_d"),
        (170.0, 24.0, 30.0, 12.0),
        "LTR fixed_d sits at end and centers vertically"
    );

    let rtl = build(LayoutDirection::Rtl);
    assert_eq!(
        rect(&rtl, "fixed_a"),
        (180.0, 0.0, 20.0, 10.0),
        "RTL fixed_a mirrors to right edge"
    );
    assert_eq!(
        rect(&rtl, "weighted_b"),
        (130.0, 0.0, 40.0, 10.0),
        "RTL weighted_b follows fixed_a from right"
    );
    assert_eq!(
        rect(&rtl, "weighted_c"),
        (40.0, 46.0, 80.0, 14.0),
        "RTL weighted_c aligns to bottom"
    );
    assert_eq!(
        rect(&rtl, "fixed_d"),
        (0.0, 24.0, 30.0, 12.0),
        "RTL fixed_d sits at left edge and centers vertically"
    );
}

#[test]
fn small_row_with_non_fill_weight_keeps_child_intrinsic_width() {
    let mut composition = cranpose_ui::run_test_composition(|| {
        Row(
            Modifier::empty().size_points(120.0, 20.0),
            RowSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .size_points(20.0, 10.0)
                        .content_description("fixed"),
                    BoxSpec::default(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .weight_with_fill(1.0, false)
                        .content_description("loose_weighted"),
                    BoxSpec::default(),
                    || {
                        Box(
                            Modifier::empty().size_points(25.0, 10.0),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
                Box(
                    Modifier::empty()
                        .weight(1.0)
                        .height(10.0)
                        .content_description("fill_weighted"),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let layout = layout_composition(&mut composition, Size::new(120.0, 20.0));
    assert_eq!(
        rect(&layout, "loose_weighted"),
        (20.0, 0.0, 25.0, 10.0),
        "weight_with_fill(1.0, false) keeps child width 25 inside 50px share"
    );
    assert_eq!(
        rect(&layout, "fill_weighted"),
        (45.0, 0.0, 50.0, 10.0),
        "next weighted child starts immediately after loose child's actual width"
    );
}

#[test]
fn small_row_with_weighted_and_baseline_children_aligns_baselines() {
    let mut composition = cranpose_ui::run_test_composition(|| {
        Row(Modifier::empty().width(200.0), RowSpec::default(), || {
            Text(
                "small",
                Modifier::empty().align_by_baseline(),
                mono_style(10.0),
            );
            Text(
                "weighted",
                Modifier::empty().weight(1.0).align_by_baseline(),
                mono_style(20.0),
            );
            Box(
                Modifier::empty()
                    .size_points(20.0, 10.0)
                    .content_description("badge"),
                BoxSpec::default(),
                || {},
            );
        });
    });
    let layout = layout_composition(&mut composition, Size::new(200.0, 100.0));
    let row = layout.root();
    let small_top = text_top(row, "small");
    let weighted_top = text_top(row, "weighted");
    let small_width = find_text(row, "small").expect("small text").rect.width;
    let weighted_width = find_text(row, "weighted")
        .expect("weighted text")
        .rect
        .width;

    assert_eq!(
        small_top + 8.0,
        weighted_top + 16.0,
        "10sp and 20sp baselines must align in a <= 4 child weighted Row"
    );
    assert_eq!(
        small_top, 8.0,
        "10sp text shifts down by baseline difference"
    );
    assert_eq!(weighted_top, 0.0, "20sp weighted text sits at row top");
    assert_eq!(
        weighted_width,
        200.0 - small_width - 20.0,
        "weighted baseline child receives remaining width"
    );
    assert_eq!(
        rect(&layout, "badge").0,
        200.0 - 20.0,
        "fixed child sits after weighted child"
    );
}

#[test]
fn small_column_with_mixed_weights_and_rtl_aligns_children() {
    let mut composition = cranpose_ui::run_test_composition(|| {
        ProvideLayoutDirection(LayoutDirection::Rtl, || {
            Column(
                Modifier::empty().size_points(100.0, 160.0),
                ColumnSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .size_points(20.0, 20.0)
                            .content_description("top"),
                        BoxSpec::default(),
                        || {},
                    );
                    Box(
                        Modifier::empty()
                            .width(30.0)
                            .weight(1.0)
                            .alignInColumn(HorizontalAlignment::CenterHorizontally)
                            .content_description("mid_w1"),
                        BoxSpec::default(),
                        || {},
                    );
                    Box(
                        Modifier::empty()
                            .width(40.0)
                            .weight(2.0)
                            .alignInColumn(HorizontalAlignment::End)
                            .content_description("mid_w2"),
                        BoxSpec::default(),
                        || {},
                    );
                    Box(
                        Modifier::empty()
                            .size_points(10.0, 20.0)
                            .content_description("bottom"),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
    let layout = layout_composition(&mut composition, Size::new(100.0, 160.0));
    assert_eq!(
        rect(&layout, "top"),
        (80.0, 0.0, 20.0, 20.0),
        "RTL Start places fixed top child on right edge"
    );
    assert_eq!(
        rect(&layout, "mid_w1"),
        (35.0, 20.0, 30.0, 40.0),
        "weight 1 gets 40px height and centers horizontally"
    );
    assert_eq!(
        rect(&layout, "mid_w2"),
        (0.0, 60.0, 40.0, 80.0),
        "weight 2 gets 80px height and End places on left edge in RTL"
    );
    assert_eq!(
        rect(&layout, "bottom"),
        (90.0, 140.0, 10.0, 20.0),
        "fixed bottom child sits at y=140 on right edge"
    );
}

#[test]
fn single_child_box_respects_alignment_override_rtl_and_min_propagation() {
    let measure_box = |direction: LayoutDirection,
                       content_alignment: Alignment,
                       child_modifier: Modifier,
                       propagate_min: bool| {
        let mut composition = cranpose_ui::run_test_composition(move || {
            let child_modifier = child_modifier.clone();
            ProvideLayoutDirection(direction, move || {
                Box(
                    Modifier::empty()
                        .width_in(80.0, 100.0)
                        .height_in(60.0, 80.0),
                    BoxSpec::default()
                        .content_alignment(content_alignment)
                        .propagate_min_constraints(propagate_min),
                    move || {
                        Box(
                            child_modifier.clone().content_description("child"),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            });
        });
        layout_composition(&mut composition, Size::new(100.0, 80.0))
    };

    let ltr_default = measure_box(
        LayoutDirection::Ltr,
        Alignment::BOTTOM_END,
        Modifier::empty().size_points(30.0, 20.0),
        false,
    );
    assert_eq!(
        rect(&ltr_default, "child"),
        (50.0, 40.0, 30.0, 20.0),
        "1-child Box aligns child to bottom-end of 80x60 min bounds in LTR"
    );

    let rtl_default = measure_box(
        LayoutDirection::Rtl,
        Alignment::BOTTOM_END,
        Modifier::empty().size_points(30.0, 20.0),
        false,
    );
    assert_eq!(
        rect(&rtl_default, "child"),
        (0.0, 40.0, 30.0, 20.0),
        "1-child Box mirrors bottom-end to physical left in RTL"
    );

    let ltr_override = measure_box(
        LayoutDirection::Ltr,
        Alignment::TOP_START,
        Modifier::empty()
            .size_points(30.0, 20.0)
            .align(Alignment::CENTER_END),
        false,
    );
    assert_eq!(
        rect(&ltr_override, "child"),
        (50.0, 20.0, 30.0, 20.0),
        "1-child Box respects child .align override"
    );

    let propagated = measure_box(
        LayoutDirection::Ltr,
        Alignment::CENTER,
        Modifier::empty(),
        true,
    );
    assert_eq!(
        rect(&propagated, "child"),
        (0.0, 0.0, 80.0, 60.0),
        "1-child Box propagates min constraints when propagate_min_constraints is true"
    );
}

#[test]
fn weighted_row_distributes_rounding_remainder_on_device_pixel_grid() {
    let measure_weights = |density: f32, width: f32, weights: &'static [f32]| {
        let mut composition = cranpose_ui::run_test_composition(move || {
            ProvideDensity(Density::new(density, 1.0), move || {
                Row(
                    Modifier::empty().size_points(width, 20.0),
                    RowSpec::default(),
                    move || {
                        for (index, &weight) in weights.iter().enumerate() {
                            Box(
                                Modifier::empty()
                                    .weight(weight, true)
                                    .height(10.0)
                                    .content_description(format!("w_{index}")),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    },
                );
            });
        });
        let layout = layout_composition(&mut composition, Size::new(width.ceil(), 20.0));
        (0..weights.len())
            .map(|index| rect(&layout, &format!("w_{index}")))
            .collect::<Vec<_>>()
    };

    // 100 / 3 rounds down to 33 each, leaving 1 pixel handed to the first child: 34, 33, 33.
    let thirds = measure_weights(1.0, 100.0, &[1.0, 1.0, 1.0]);
    assert_eq!(
        thirds,
        vec![
            (0.0, 0.0, 34.0, 10.0),
            (34.0, 0.0, 33.0, 10.0),
            (67.0, 0.0, 33.0, 10.0),
        ],
        "equal weights in 100dp at density 1 distribute remainder pixel to first child"
    );

    // 101 / 2 rounds up to 51 each, 1 pixel too many, which the first child gives back: 50, 51.
    let halves = measure_weights(1.0, 101.0, &[1.0, 1.0]);
    assert_eq!(
        halves,
        vec![(0.0, 0.0, 50.0, 10.0), (50.0, 0.0, 51.0, 10.0)],
        "equal weights in 101dp at density 1 deduct overflow pixel from first child"
    );

    // At density 2, 10.5dp = 21 device pixels split 1:2 -> 7px (3.5dp) and 14px (7.0dp), whole device pixels.
    let scaled = measure_weights(2.0, 10.5, &[1.0, 2.0]);
    assert_eq!(
        scaled[0].2 + scaled[1].2,
        10.5,
        "weighted children at density 2 sum to the full container width"
    );
    assert_eq!(
        (scaled[0].2 * 2.0).fract(),
        0.0,
        "first weighted child lands on whole device pixels at density 2"
    );
    assert_eq!(
        (scaled[1].2 * 2.0).fract(),
        0.0,
        "second weighted child lands on whole device pixels at density 2"
    );
}

#[test]
fn flow_row_multiline_places_ltr_and_rtl() {
    let items: &[(f32, f32)] = &[
        (30.0, 10.0),
        (40.0, 20.0),
        (20.0, 12.0),
        (50.0, 15.0),
        (85.0, 10.0),
        (10.0, 10.0),
    ];

    let measure_flow = |direction: LayoutDirection, width: f32| {
        let mut composition = cranpose_ui::run_test_composition(move || {
            ProvideLayoutDirection(direction, move || {
                FlowRow(
                    Modifier::empty().width_in(0.0, width),
                    FlowSpec::new()
                        .main_axis_spacing(8.0)
                        .cross_axis_spacing(6.0),
                    move || {
                        for (index, &(w, h)) in items.iter().enumerate() {
                            Box(
                                Modifier::empty()
                                    .size_points(w, h)
                                    .content_description(format!("flow_{index}")),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    },
                );
            });
        });
        let layout = layout_composition(&mut composition, Size::new(width, 200.0));
        (0..items.len())
            .map(|index| rect(&layout, &format!("flow_{index}")))
            .collect::<Vec<_>>()
    };

    // Width 100 wraps into 3 lines:
    // Line 1 (y=0, h=20): [30x10 @ x=0, 40x20 @ x=38] (line width = 78)
    // Line 2 (y=26, h=15): [20x12 @ x=0, 50x15 @ x=28] (line width = 78)
    // Line 3 (y=47, h=10): [85x10 @ x=0] (longest line = 85 -> container width = 85)
    // Line 4 (y=63, h=10): [10x10 @ x=0]
    let ltr = measure_flow(LayoutDirection::Ltr, 100.0);
    assert_eq!(
        ltr,
        vec![
            (0.0, 0.0, 30.0, 10.0),
            (38.0, 0.0, 40.0, 20.0),
            (0.0, 26.0, 20.0, 12.0),
            (28.0, 26.0, 50.0, 15.0),
            (0.0, 47.0, 85.0, 10.0),
            (0.0, 63.0, 10.0, 10.0),
        ],
        "LTR FlowRow (> 4 children) wraps and advances lines with spacing"
    );

    // Container width resolves to longest_line = 85, so RTL mirrors against 85.
    let rtl = measure_flow(LayoutDirection::Rtl, 100.0);
    assert_eq!(
        rtl,
        vec![
            (55.0, 0.0, 30.0, 10.0),
            (7.0, 0.0, 40.0, 20.0),
            (65.0, 26.0, 20.0, 12.0),
            (7.0, 26.0, 50.0, 15.0),
            (0.0, 47.0, 85.0, 10.0),
            (75.0, 63.0, 10.0, 10.0),
        ],
        "RTL FlowRow (> 4 children) mirrors each item against resolved container width 85"
    );

    // Re-running with a wider bound keeps the third child on line 1 without stale state.
    let wide_ltr = measure_flow(LayoutDirection::Ltr, 200.0);
    assert_eq!(
        wide_ltr[2],
        (86.0, 0.0, 20.0, 12.0),
        "FlowRow remeasured at 200px keeps third child on line 1"
    );
}

#[composable]
fn ResizableLazyRow(index: usize, grown: MutableState<bool>) {
    let height = if grown.value() { 36.0 } else { 20.0 };
    Text(
        format!("Item {index}"),
        Modifier::empty().height(height),
        TextStyle::default(),
    );
}

#[derive(Clone, Copy)]
enum IdlePrefetch {
    Off,
    On,
}

fn settle_and_render_texts(
    context: &Rc<AppContext>,
    composition: &mut Composition<MemoryApplier>,
    viewport: Size,
) -> Vec<(String, f32)> {
    while context
        .enter(|| composition.process_invalid_scopes())
        .expect("recompose")
    {}
    context.enter(|| {
        let root = composition.root().expect("root");
        let runtime = composition.runtime_handle();
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(runtime);
        let layout = applier.compute_layout(root, viewport).expect("lazy layout");
        applier.borrow().clear_runtime_handle();
        HeadlessRenderer::new()
            .render(&layout)
            .operations()
            .iter()
            .filter_map(|op| match op {
                RenderOp::Text { rect, value, .. } => Some((value.clone(), rect.y)),
                _ => None,
            })
            .collect()
    })
}

struct LazyHarness {
    context: Rc<AppContext>,
    composition: Composition<MemoryApplier>,
    state: LazyListState,
    grown: MutableState<bool>,
}

impl LazyHarness {
    fn new(idle_prefetch: IdlePrefetch) -> Self {
        set_idle_prefetch_passes(matches!(idle_prefetch, IdlePrefetch::On));
        let context = AppContext::new();
        context.enter(|| set_lazy_prefetch_clock(counting_clock));
        let mut composition = Composition::new(MemoryApplier::new());
        let state_cell = Rc::new(Cell::new(None));
        let grown_cell = Rc::new(Cell::new(None));
        let state_capture = Rc::clone(&state_cell);
        let grown_capture = Rc::clone(&grown_cell);
        context
            .enter(|| {
                composition.render(location_key(file!(), line!(), column!()), move || {
                    let state = rememberLazyListState();
                    let grown = rememberMutableStateOf(|| false);
                    state_capture.set(Some(state));
                    grown_capture.set(Some(grown));
                    LazyColumn(
                        Modifier::empty().fill_max_size(),
                        state,
                        LazyColumnSpec::default(),
                        move |scope| {
                            scope.items(LazyItems::new(40), move |index| {
                                Column(
                                    Modifier::empty().fill_max_width(),
                                    ColumnSpec::default(),
                                    move || {
                                        ResizableLazyRow(index, grown);
                                    },
                                );
                            });
                        },
                    );
                })
            })
            .expect("lazy harness render");
        Self {
            context,
            composition,
            state: state_cell.get().expect("list state"),
            grown: grown_cell.get().expect("grown state"),
        }
    }

    fn settle_and_texts(&mut self) -> Vec<(String, f32)> {
        settle_and_render_texts(
            &self.context,
            &mut self.composition,
            Size::new(320.0, 120.0),
        )
    }
}

#[test]
fn lazy_list_remeasure_matched_updates_in_place_and_gates_clock() {
    let _reset = IdlePrefetchReset;
    TEST_CLOCK_NOW.with(|now| now.set(Some(Instant::now())));
    TEST_CLOCK_STEP.with(|step| step.set(Duration::from_millis(2)));
    TEST_CLOCK_CALLS.with(|calls| calls.set(0));

    // When idle prefetch passes are off, neither initial compose nor remeasure nor recycle polls the clock.
    let mut off_harness = LazyHarness::new(IdlePrefetch::Off);
    let initial = off_harness.settle_and_texts();
    assert_eq!(
        TEST_CLOCK_CALLS.with(Cell::get),
        0,
        "composing lazy items with idle prefetch off must not read the clock"
    );
    assert_eq!(
        initial[1],
        ("Item 1".to_owned(), 20.0),
        "Item 1 starts at y=20 before growth"
    );

    off_harness.context.enter(|| off_harness.grown.set(true));
    let remeasured = off_harness.settle_and_texts();
    assert_eq!(
        TEST_CLOCK_CALLS.with(Cell::get),
        0,
        "RemeasureMatched must not read the clock"
    );
    assert_eq!(
        remeasured[1],
        ("Item 1".to_owned(), 36.0),
        "Item 1 moves to y=36 after matched child remeasure updates cache in place"
    );

    off_harness
        .context
        .enter(|| off_harness.state.scroll_to_item(20, 0.0));
    let scrolled = off_harness.settle_and_texts();
    assert_eq!(
        scrolled[0],
        ("Item 20".to_owned(), 0.0),
        "scrolled viewport starts at Item 20"
    );
    off_harness
        .context
        .enter(|| off_harness.state.scroll_to_item(0, 0.0));
    let back = off_harness.settle_and_texts();
    assert_eq!(
        back[1],
        ("Item 1".to_owned(), 36.0),
        "scrolling back preserves grown height after pool reuse"
    );
    assert_eq!(
        TEST_CLOCK_CALLS.with(Cell::get),
        0,
        "scroll/recycle with idle prefetch off must not read the clock"
    );

    // When idle prefetch passes are active, initial compose records EMA cost, while Remeasure still skips the clock.
    TEST_CLOCK_CALLS.with(|calls| calls.set(0));
    let mut on_harness = LazyHarness::new(IdlePrefetch::On);
    drop(on_harness.settle_and_texts());
    let compose_calls = TEST_CLOCK_CALLS.with(Cell::get);
    assert!(
        compose_calls > 0,
        "composing items with idle prefetch on must record timing"
    );
    let recorded_cost = on_harness.context.enter(lazy_prefetch_pass_cost);
    assert!(
        recorded_cost > Duration::ZERO,
        "idle prefetch EMA item cost must stay populated, got {recorded_cost:?}"
    );

    TEST_CLOCK_CALLS.with(|calls| calls.set(0));
    on_harness.context.enter(|| on_harness.grown.set(true));
    let on_remeasured = on_harness.settle_and_texts();
    assert_eq!(
        TEST_CLOCK_CALLS.with(Cell::get),
        0,
        "RemeasureMatched must skip lazy_prefetch_now even when idle prefetch passes are active"
    );
    assert_eq!(
        on_remeasured[1],
        ("Item 1".to_owned(), 36.0),
        "RemeasureMatched with idle prefetch on updates layout in place"
    );
}

#[test]
fn lazy_list_remeasure_changed_updates_when_slot_root_children_change() {
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let two_roots = Rc::new(Cell::new(None));
    let two_roots_capture = Rc::clone(&two_roots);

    context
        .enter(|| {
            composition.render(Key(9101), move || {
                let list = rememberLazyListState();
                let split = rememberMutableStateOf(|| false);
                two_roots_capture.set(Some(split));
                LazyColumn(
                    Modifier::empty().fill_max_size(),
                    list,
                    LazyColumnSpec::default(),
                    move |scope| {
                        scope.items(LazyItems::new(4), move |index| {
                            Text(
                                format!("Head {index}"),
                                Modifier::empty().height(20.0),
                                TextStyle::default(),
                            );
                            if index == 0 && split.value() {
                                Text(
                                    "Extra 0".to_owned(),
                                    Modifier::empty().height(16.0),
                                    TextStyle::default(),
                                );
                            }
                        });
                    },
                );
            })
        })
        .expect("render");

    let viewport = Size::new(200.0, 140.0);
    let before = settle_and_render_texts(&context, &mut composition, viewport);
    assert_eq!(
        before,
        vec![
            ("Head 0".to_owned(), 0.0),
            ("Head 1".to_owned(), 20.0),
            ("Head 2".to_owned(), 40.0),
            ("Head 3".to_owned(), 60.0),
        ],
        "initial multi-item positions"
    );

    context.enter(|| two_roots.get().expect("split").set(true));
    let after = settle_and_render_texts(&context, &mut composition, viewport);
    assert_eq!(
        after,
        vec![
            ("Head 0".to_owned(), 0.0),
            ("Extra 0".to_owned(), 20.0),
            ("Head 1".to_owned(), 36.0),
            ("Head 2".to_owned(), 56.0),
            ("Head 3".to_owned(), 76.0),
        ],
        "adding a second root inside item 0 shifts subsequent items accurately"
    );
}
