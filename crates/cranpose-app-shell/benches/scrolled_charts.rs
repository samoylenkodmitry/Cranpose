// Amplifies scrolled chart-dashboard scroll and hover-fade work (#2576):
// a long `vertical_scroll` `Column` of cards, each with translucent 200-point
// stroked curves, translucent bands, hoverable/toggleable bar rows, and text.

#![allow(clippy::print_stdout, reason = "a benchmark prints its numbers")]

use std::{
    alloc::System,
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

use cranpose_app_shell::{AppShell, WheelScroll};
use cranpose_core::{MutableState, location_key, remember, rememberMutableStateOf};
use cranpose_render_common::scene_store::{ItemRef, LayerRef};
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, Column, ColumnSpec, DrawStyle, LinearArrangement, Modifier,
    Path, Point, PointerEventKind, PointerInputScope, Row, RowSpec, ScrollState, Size, Stroke,
    Text, TextStyle, composable,
};
use cranpose_ui_graphics::DrawPrimitive;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[path = "support/graph_renderer.rs"]
mod graph_renderer;
use graph_renderer::GraphRenderer;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const CARD_COUNT: usize = 12;
const SERIES_PER_CARD: usize = 8;
const POINTS_PER_SERIES: usize = 200;
const WHEEL_WARMUP: usize = 8;
const WHEEL_FRAMES: usize = 120;
const HOVER_WARMUP: usize = 4;
const HOVER_FRAMES: usize = 60;

fn arg_or(name: &str, default: usize) -> usize {
    let prefix = format!("--{name}=");
    std::env::args()
        .find_map(|arg| arg.strip_prefix(&prefix).and_then(|v| v.parse().ok()))
        .unwrap_or(default)
}

fn count_image_primitives(layer: LayerRef<'_>) -> usize {
    let mut count = 0;
    for item in layer.items() {
        match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                count += count_image_primitives(child);
            }
            ItemRef::Draw(draw) => {
                if matches!(draw.primitive, DrawPrimitive::Image { .. }) {
                    count += 1;
                }
            }
            ItemRef::Run(_) | ItemRef::Shape(_) | ItemRef::Text(_) => {}
        }
    }
    count
}

fn draw_chart_series(
    scope: &mut dyn cranpose_ui::DrawScope,
    card: usize,
    hovered: Option<usize>,
    step_phase: u32,
) {
    let size = scope.size();
    let dx = size.width / (POINTS_PER_SERIES - 1) as f32;
    for series in 0..SERIES_PER_CARD {
        let weight = match hovered {
            Some(active) if active == series => 1.0,
            Some(_) => 0.18 + ((step_phase % 10) as f32) * 0.02,
            None => 0.85,
        };
        let width = if hovered == Some(series) { 3.0 } else { 1.5 };
        let mut line = Path::new();
        for point in 0..POINTS_PER_SERIES {
            let x = point as f32 * dx;
            // Mix flat stretches and sharp spikes like real FPS curves.
            let y = if (point / 20 + series) % 3 == 0 {
                36.0 + series as f32 * 14.0
            } else {
                let wave = ((point * 7 + series * 13 + card * 5) % 23) as f32;
                (24.0 + series as f32 * 12.0 + wave * 2.2).min(size.height - 8.0)
            };
            if point == 0 {
                line.move_to(Point::new(x, y));
            } else {
                line.line_to(Point::new(x, y));
            }
        }
        let color = Color(
            ((series * 53 + 40) % 220) as f32 / 255.0,
            ((series * 97 + 60) % 220) as f32 / 255.0,
            ((series * 139 + 80) % 220) as f32 / 255.0,
            weight,
        );
        scope.draw_path(
            &line,
            Brush::solid(color),
            DrawStyle::Stroke(Stroke::new(width)),
        );
    }
}

#[composable]
fn SeriesRow(card: usize, series: usize, hover_events: Rc<Cell<u32>>) {
    Row(
        Modifier::empty()
            .fill_max_width()
            .height(24.0)
            .pointer_input((card, series), move |scope: PointerInputScope| {
                let hover_events = Rc::clone(&hover_events);
                async move {
                    scope
                        .await_pointer_event_scope(|events| async move {
                            loop {
                                let event = events.await_pointer_event().await;
                                if matches!(
                                    event.kind,
                                    PointerEventKind::Enter
                                        | PointerEventKind::Move
                                        | PointerEventKind::Exit
                                ) {
                                    hover_events.set(hover_events.get() + 1);
                                }
                            }
                        })
                        .await;
                }
            }),
        RowSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .size(Size::new(10.0, 10.0))
                    .background(Color(0.2, 0.5, 0.9, 1.0)),
                BoxSpec::default(),
                || {},
            );
            Text(
                format!("Series {series}: 60.0 shown · 60.0 drawn"),
                Modifier::empty().padding_horizontal(8.0),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn ChartCard(
    card: usize,
    canvas_draws: Rc<Cell<u32>>,
    hover_events: Rc<Cell<u32>>,
    active_series: MutableState<Option<usize>>,
    fade_step: MutableState<u32>,
) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(Color(0.96, 0.97, 0.99, 1.0))
            .rounded_corners(12.0)
            .padding(12.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(6.0)),
        move || {
            Text(
                format!("Benchmark Card #{card}"),
                Modifier::empty(),
                TextStyle::default(),
            );
            let draws = Rc::clone(&canvas_draws);
            Canvas(
                Modifier::empty().fill_max_width().height(160.0),
                move |scope| {
                    draws.set(draws.get() + 1);
                    draw_chart_series(scope, card, active_series.get(), fade_step.get());
                },
            );
            for series in 0..SERIES_PER_CARD {
                SeriesRow(card, series, Rc::clone(&hover_events));
            }
        },
    );
}

fn run_wheel_phase(
    shell: &mut AppShell<GraphRenderer>,
    scroll: ScrollState,
    canvas_draws: &Cell<u32>,
    hover_events: &Cell<u32>,
    initial_masks: usize,
    wheel_frames: usize,
) {
    for tick in 0..WHEEL_WARMUP {
        let dir = if tick.is_multiple_of(2) { -45.0 } else { 45.0 };
        assert!(
            shell.wheel_scrolled_at(
                640.0,
                450.0,
                WheelScroll::new(Point::new(0.0, dir), 100 + tick as u64 * 16),
            ),
            "warmup wheel scroll step {tick} must scroll"
        );
        shell.update_at_frame_time_nanos((tick as u64 + 2) * 16_000_000);
    }

    canvas_draws.set(0);
    hover_events.set(0);
    shell.renderer().rebuilds = 0;
    shell.renderer().updates = 0;
    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for tick in 0..wheel_frames {
        let dir = if (tick / 40).is_multiple_of(2) {
            -55.0
        } else {
            55.0
        };
        assert!(
            shell.wheel_scrolled_at(
                640.0,
                450.0,
                WheelScroll::new(Point::new(0.0, dir), 1_000 + tick as u64 * 16),
            ),
            "measured wheel scroll step {tick} must scroll"
        );
        shell.update_at_frame_time_nanos((tick as u64 + 20) * 16_000_000);
    }
    let wheel_elapsed = started.elapsed().as_nanos();
    let wheel_stats = region.change();
    assert_eq!(
        canvas_draws.get(),
        0,
        "wheel scroll over unchanged charts must not re-run Canvas closures"
    );
    assert_eq!(
        hover_events.get(),
        0,
        "stationary-cursor wheel scroll must not synthesize hover events"
    );
    assert!(
        scroll.metrics().max_offset > 1_000.0,
        "scrolled chart column must overflow viewport"
    );
    println!(
        "{{\"benchmark\":\"scrolled_charts\",\"phase\":\"wheel_scroll\",\"cards\":{CARD_COUNT},\"series_per_card\":{SERIES_PER_CARD},\"points\":{POINTS_PER_SERIES},\"frames\":{wheel_frames},\"canvas_draws\":{},\"hover_events\":{},\"mask_images\":{initial_masks},\"allocations\":{},\"bytes_allocated\":{},\"ns_per_frame\":{}}}",
        canvas_draws.get(),
        hover_events.get(),
        wheel_stats.allocations,
        wheel_stats.bytes_allocated,
        wheel_elapsed / wheel_frames.max(1) as u128,
    );
}

fn run_hover_phase(
    shell: &mut AppShell<GraphRenderer>,
    active_series: MutableState<Option<usize>>,
    fade_step: MutableState<u32>,
    hover_frames: usize,
) {
    for tick in 0..HOVER_WARMUP {
        let phase = u32::try_from(tick + 1).expect("hover warmup tick fits in u32");
        shell.app_context().enter(|| {
            active_series.set(Some(tick % SERIES_PER_CARD));
            fade_step.set(phase);
        });
        shell.update_at_frame_time_nanos((tick as u64 + 300) * 16_000_000);
    }

    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for tick in 0..hover_frames {
        let phase = u32::try_from(tick + 10).expect("hover frame tick fits in u32");
        shell.app_context().enter(|| {
            active_series.set(Some((tick / 4) % SERIES_PER_CARD));
            fade_step.set(phase);
        });
        shell.update_at_frame_time_nanos((tick as u64 + 400) * 16_000_000);
    }
    let hover_elapsed = started.elapsed().as_nanos();
    let hover_stats = region.change();
    let hover_masks = count_image_primitives(shell.scene().root_layer().expect("root layer"));
    assert_eq!(
        hover_masks, 0,
        "hover-animated translucent chart curves must stay on GPU trapezoids with zero coverage_mask fallback"
    );
    println!(
        "{{\"benchmark\":\"scrolled_charts\",\"phase\":\"hover_fade\",\"cards\":{CARD_COUNT},\"series_per_card\":{SERIES_PER_CARD},\"points\":{POINTS_PER_SERIES},\"frames\":{hover_frames},\"mask_images\":{hover_masks},\"allocations\":{},\"bytes_allocated\":{},\"ns_per_frame\":{}}}",
        hover_stats.allocations,
        hover_stats.bytes_allocated,
        hover_elapsed / hover_frames.max(1) as u128,
    );
}

fn run_mask_fade_phase(
    shell: &mut AppShell<GraphRenderer>,
    mask_alpha: MutableState<f32>,
    hover_frames: usize,
) {
    // Warm the step-polygon coverage mask cache once, then animate opacity
    // across frames to measure steady-state mask cache reuse.
    shell.app_context().enter(|| mask_alpha.set(0.8));
    shell.update_at_frame_time_nanos(700 * 16_000_000);

    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for tick in 0..hover_frames {
        let alpha = 0.2 + ((tick % 10) as f32) * 0.07;
        shell.app_context().enter(|| mask_alpha.set(alpha));
        shell.update_at_frame_time_nanos((tick as u64 + 710) * 16_000_000);
    }
    let elapsed = started.elapsed().as_nanos();
    let stats = region.change();
    println!(
        "{{\"benchmark\":\"scrolled_charts\",\"phase\":\"mask_fade\",\"frames\":{hover_frames},\"allocations\":{},\"bytes_allocated\":{},\"ns_per_frame\":{}}}",
        stats.allocations,
        stats.bytes_allocated,
        elapsed / hover_frames.max(1) as u128,
    );
}

fn draw_step_mask(scope: &mut dyn cranpose_ui::DrawScope, alpha: f32) {
    let mut step = Path::new();
    step.move_to(Point::new(0.0, 0.0));
    step.line_to(Point::new(120.0, 0.0));
    step.line_to(Point::new(120.0, 24.0));
    step.line_to(Point::new(240.0, 24.0));
    step.line_to(Point::new(240.0, 48.0));
    step.line_to(Point::new(0.0, 48.0));
    step.close();
    scope.draw_path(
        &step,
        Brush::solid(Color(0.2, 0.6, 0.9, alpha)),
        DrawStyle::Fill,
    );
}

fn main() {
    let wheel_frames = arg_or("wheel-frames", WHEEL_FRAMES);
    let hover_frames = arg_or("hover-frames", HOVER_FRAMES);

    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let active_slot: Rc<RefCell<Option<MutableState<Option<usize>>>>> = Rc::new(RefCell::new(None));
    let fade_slot: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
    let mask_alpha_slot: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let canvas_draws = Rc::new(Cell::new(0u32));
    let hover_events = Rc::new(Cell::new(0u32));

    let scroll_out = Rc::clone(&scroll_slot);
    let active_out = Rc::clone(&active_slot);
    let fade_out = Rc::clone(&fade_slot);
    let mask_alpha_out = Rc::clone(&mask_alpha_slot);
    let draws_in = Rc::clone(&canvas_draws);
    let hover_in = Rc::clone(&hover_events);

    let mut shell = AppShell::new(
        GraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let active_series = rememberMutableStateOf(|| None::<usize>);
            let fade_step = rememberMutableStateOf(|| 0u32);
            let mask_alpha = rememberMutableStateOf(|| 0.0_f32);
            *scroll_out.borrow_mut() = Some(scroll);
            *active_out.borrow_mut() = Some(active_series);
            *fade_out.borrow_mut() = Some(fade_step);
            *mask_alpha_out.borrow_mut() = Some(mask_alpha);

            let draws = Rc::clone(&draws_in);
            let hover_events = Rc::clone(&hover_in);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false)
                    .padding(12.0),
                ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(12.0)),
                move || {
                    Canvas(
                        Modifier::empty().size(Size::new(240.0, 48.0)),
                        move |scope| {
                            let alpha = mask_alpha.get();
                            if alpha > 0.0 {
                                draw_step_mask(scope, alpha);
                            }
                        },
                    );
                    for card in 0..CARD_COUNT {
                        ChartCard(
                            card,
                            Rc::clone(&draws),
                            Rc::clone(&hover_events),
                            active_series,
                            fade_step,
                        );
                    }
                },
            );
        },
    );
    shell.set_buffer_size(1280, 900);
    shell.set_viewport(1280.0, 900.0);
    shell.update_at_frame_time_nanos(16_000_000);

    let scroll = scroll_slot.borrow().expect("scroll state initialized");
    let active_series = active_slot.borrow().expect("active series initialized");
    let fade_step = fade_slot.borrow().expect("fade step initialized");
    let mask_alpha = mask_alpha_slot.borrow().expect("mask alpha initialized");
    let initial_masks = count_image_primitives(shell.scene().root_layer().expect("root layer"));
    assert_eq!(
        initial_masks, 0,
        "translucent open polylines must slice to GPU trapezoids without CPU mask fallback"
    );

    run_wheel_phase(
        &mut shell,
        scroll,
        &canvas_draws,
        &hover_events,
        initial_masks,
        wheel_frames,
    );
    run_hover_phase(&mut shell, active_series, fade_step, hover_frames);
    run_mask_fade_phase(&mut shell, mask_alpha, hover_frames);
}
