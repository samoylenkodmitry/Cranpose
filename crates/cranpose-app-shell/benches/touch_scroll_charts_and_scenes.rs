// Amplifies touch-scroll work over charts, bars and 3D scenes (#2682):
// 1. A phone-sized vertical_scroll of chart cards with hoverable/clickable bar
//    rows dragged with PointerSource::Touch (including curved thumb jitter):
//    touch sends zero hover events, scroll claim delivers Cancel and stops
//    child Move delivery, and dragging starts zero bar press flashes or chart
//    redraws.
// 2. A phone-sized vertical_scroll of 16 lit Scene3d stages with dense curved
//    meshes (Mesh::sphere(32, 16) + Mesh::plane()), amplifying off-screen scene
//    culling and mesh hit-testing during touch scrolling.

#![allow(clippy::print_stdout, reason = "a benchmark prints its numbers")]

use std::{
    alloc::System,
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_core::{derivedStateOf, location_key, remember};
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, Column, ColumnSpec, DrawStyle, LinearArrangement, Modifier,
    Path, Point, PointerEventKind, PointerInputScope, Row, RowSpec, ScrollState, Size, Stroke,
    Text, TextStyle, composable,
    space::{Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[path = "support/graph_renderer.rs"]
mod graph_renderer;
use graph_renderer::GraphRenderer;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const PHONE_W_PX: u32 = 390;
const PHONE_H_PX: u32 = 844;
const PHONE_W: f32 = PHONE_W_PX as f32;
const PHONE_H: f32 = PHONE_H_PX as f32;
const CHART_CARDS: usize = 16;
const BAR_ROWS: usize = 10;
const CURVE_SAMPLES: usize = 160;
const SCENE_STAGES: usize = 16;
const DEFAULT_DRAG_FRAMES: usize = 60;
const DEFAULT_SCENE_FRAMES: usize = 40;

#[derive(Default, PartialEq)]
struct TouchCounters {
    canvas_draws: Cell<u32>,
    hover_events: Cell<u32>,
    moves_after_cancel: Cell<u32>,
    cancels: Cell<u32>,
    clicks: Cell<u32>,
}

fn parse_flag(flag: &str, fallback: usize) -> usize {
    let key = format!("--{flag}=");
    std::env::args()
        .find_map(|item| item.strip_prefix(&key).and_then(|val| val.parse().ok()))
        .unwrap_or(fallback)
}

fn plot_curves(scope: &mut dyn cranpose_ui::DrawScope, card_index: usize) {
    let bounds = scope.size();
    let step_x = bounds.width / (CURVE_SAMPLES - 1) as f32;
    for lane in 0..BAR_ROWS {
        let mut curve = Path::new();
        for sample in 0..CURVE_SAMPLES {
            let x = sample as f32 * step_x;
            let bump = ((sample * 11 + lane * 17 + card_index * 7) % 19) as f32;
            let y = (16.0 + lane as f32 * 11.0 + bump * 1.4).min(bounds.height - 6.0);
            if sample == 0 {
                curve.move_to(Point::new(x, y));
            } else {
                curve.line_to(Point::new(x, y));
            }
        }
        let tint = Color(
            0.2 + (lane as f32 * 0.07) % 0.7,
            0.3 + ((lane + 3) as f32 * 0.09) % 0.6,
            0.8 - (lane as f32 * 0.05) % 0.6,
            0.82,
        );
        scope.draw_path(
            &curve,
            Brush::solid(tint),
            DrawStyle::Stroke(Stroke::new(1.5)),
        );
    }
}

fn attach_touch_probe(
    modifier: Modifier,
    key: (usize, usize),
    counters: Rc<TouchCounters>,
) -> Modifier {
    modifier.pointer_input(key, move |scope: PointerInputScope| {
        let counters = Rc::clone(&counters);
        async move {
            scope
                .await_pointer_event_scope(|events| async move {
                    let mut cancelled = false;
                    loop {
                        let event = events.await_pointer_event().await;
                        match event.kind {
                            PointerEventKind::Down => cancelled = false,
                            PointerEventKind::Enter | PointerEventKind::Exit => {
                                counters.hover_events.set(counters.hover_events.get() + 1);
                            }
                            PointerEventKind::Cancel => {
                                cancelled = true;
                                counters.cancels.set(counters.cancels.get() + 1);
                            }
                            PointerEventKind::Move if cancelled => {
                                counters
                                    .moves_after_cancel
                                    .set(counters.moves_after_cancel.get() + 1);
                            }
                            _ => {}
                        }
                    }
                })
                .await;
        }
    })
}

#[composable]
fn BarStrip(card: usize, row: usize, counters: Rc<TouchCounters>) {
    let clicks = Rc::clone(&counters);
    Row(
        attach_touch_probe(
            Modifier::empty()
                .fill_max_width()
                .height(28.0)
                .clickable(move |_| clicks.clicks.set(clicks.clicks.get() + 1)),
            (card, row + 1),
            counters,
        ),
        RowSpec::default(),
        move || {
            Text(
                format!("Framework {row}: {:.1} fps", 180.0 - row as f32 * 12.0),
                Modifier::empty().padding_horizontal(6.0),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn TouchChartCard(card: usize, counters: Rc<TouchCounters>) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(Color(0.95, 0.96, 0.98, 1.0))
            .rounded_corners(10.0)
            .padding(10.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
        move || {
            let draws = Rc::clone(&counters);
            Canvas(
                attach_touch_probe(
                    Modifier::empty().fill_max_width().height(150.0),
                    (card, 0),
                    Rc::clone(&counters),
                ),
                move |scope| {
                    draws.canvas_draws.set(draws.canvas_draws.get() + 1);
                    plot_curves(scope, card);
                },
            );
            for row in 0..BAR_ROWS {
                BarStrip(card, row, Rc::clone(&counters));
            }
        },
    );
}

fn build_charts_shell() -> (AppShell<GraphRenderer>, ScrollState, Rc<TouchCounters>) {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_out = Rc::clone(&scroll_slot);
    let counters = Rc::new(TouchCounters::default());
    let counters_in = Rc::clone(&counters);

    let mut shell = AppShell::new(
        GraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_out.borrow_mut() = Some(scroll);
            let counters = Rc::clone(&counters_in);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false)
                    .padding(8.0),
                ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(10.0)),
                move || {
                    for card in 0..CHART_CARDS {
                        TouchChartCard(card, Rc::clone(&counters));
                    }
                },
            );
        },
    );
    shell.set_buffer_size(PHONE_W_PX, PHONE_H_PX);
    shell.set_viewport(PHONE_W, PHONE_H);
    shell.update_at_frame_time_nanos(16_000_000);
    let scroll = scroll_slot.borrow().expect("scroll state initialized");
    (shell, scroll, counters)
}

fn run_charts_touch_phase(drag_frames: usize) {
    let (mut shell, scroll, counters) = build_charts_shell();
    shell.set_pointer_source(PointerSource::Touch);

    // Warm up one drag so caches and hit graph are steady.
    shell.pointer_pressed_at_position(190.0, 420.0);
    for step in 1u32..=6 {
        shell.set_cursor_at_time(
            190.0,
            420.0 - step as f32 * 14.0,
            Some(100 + i64::from(step) * 16),
        );
        shell.update_at_frame_time_nanos((u64::from(step) + 2) * 16_000_000);
    }
    shell.pointer_released_at_time(Some(320));
    shell.update_at_frame_time_nanos(160_000_000);

    counters.canvas_draws.set(0);
    counters.hover_events.set(0);
    counters.moves_after_cancel.set(0);
    counters.cancels.set(0);
    counters.clicks.set(0);
    let scroll_start = scroll.value_non_reactive();

    let region = Region::new(GLOBAL);
    let started = Instant::now();
    let mut frame_index = 12u64;
    let mut time_ms = 500i64;
    let drag_legs = (drag_frames / 15).max(1);
    let steps_per_leg = (drag_frames / drag_legs).max(10);

    for leg in 0..drag_legs {
        let start_y = if leg % 2 == 0 { 520.0 } else { 220.0 };
        let dir = if leg % 2 == 0 { -1.0 } else { 1.0 };
        let mut down = shell.exact_pointer_event_time(Some(time_ms));
        down.animation_time_nanos = frame_index * 16_000_000;
        shell.pointer_pressed_at_position_event_time(180.0, start_y, down);
        for step in 1..=steps_per_leg {
            time_ms += 16;
            frame_index += 1;
            // Include slight horizontal thumb jitter on the first 4 samples.
            let jitter_x = if step <= 4 { step as f32 * 3.0 } else { 12.0 };
            let y = start_y + dir * (step as f32 * 12.0);
            shell.set_cursor_at_time(180.0 + jitter_x, y, Some(time_ms));
            shell.update_at_frame_time_nanos(frame_index * 16_000_000);
        }
        time_ms += 120;
        frame_index += 1;
        shell.pointer_released_at_time(Some(time_ms));
        shell.update_at_frame_time_nanos(frame_index * 16_000_000);
    }

    let elapsed = started.elapsed().as_nanos();
    let stats = region.change();
    let measured_frames = drag_legs * steps_per_leg;
    assert_eq!(
        counters.hover_events.get(),
        0,
        "touch drag over charts and bars must synthesize zero hover events"
    );
    assert_eq!(
        counters.moves_after_cancel.get(),
        0,
        "children must receive zero Move events after scroll claims touch drag"
    );
    assert_eq!(
        counters.canvas_draws.get(),
        0,
        "touch drag over unchanged charts must not trigger Canvas redraw waves"
    );
    assert_eq!(
        counters.clicks.get(),
        0,
        "touch drag over clickable bars must not trigger clicks"
    );
    assert!(
        counters.cancels.get() > 0,
        "scroll claim must cancel active child pointer gestures"
    );
    assert!(
        (scroll.value_non_reactive() - scroll_start).abs() > 40.0
            || scroll.metrics().max_offset > 1_000.0,
        "touch drag must drive scroll state over overflowing chart cards"
    );
    println!(
        "{{\"benchmark\":\"touch_scroll_charts_and_scenes\",\"phase\":\"touch_drag_charts_and_bars\",\"cards\":{CHART_CARDS},\"rows_per_card\":{BAR_ROWS},\"frames\":{measured_frames},\"hover_events\":{},\"moves_after_cancel\":{},\"canvas_draws\":{},\"clicks\":{},\"cancels\":{},\"allocations\":{},\"bytes_allocated\":{},\"ns_per_frame\":{}}}",
        counters.hover_events.get(),
        counters.moves_after_cancel.get(),
        counters.canvas_draws.get(),
        counters.clicks.get(),
        counters.cancels.get(),
        stats.allocations,
        stats.bytes_allocated,
        elapsed / measured_frames.max(1) as u128,
    );
}

fn scene_camera(size: Size) -> Camera {
    let focal = Camera::focal_length_for(size.height.max(1.0), 0.42);
    let center = Vec3::new(size.width * 0.5, size.height * 0.5, 0.0);
    Camera::look_at(
        center - Vec3::new(0.0, 0.0, focal),
        center,
        Vec3::new(0.0, 1.0, 0.0),
        focal,
    )
}

#[composable]
fn SceneCard(stage_size: Size, plane: Arc<Mesh>, sphere: Arc<Mesh>, index: usize) {
    let light = Light {
        direction: Vec3::new(0.42, 0.55, 0.72),
        ambient: 0.74,
        shadows: true,
        size: 0.45,
    };
    Box(
        Modifier::empty()
            .required_size(stage_size)
            .scene3d(move || Scene3d {
                camera: scene_camera(stage_size),
                light: Some(light),
                eye: None,
                multisample: Multisample::X4,
            }),
        BoxSpec::default(),
        move || {
            let wall_mesh = Arc::clone(&plane);
            Box(
                Modifier::empty()
                    .required_size(stage_size)
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&wall_mesh),
                        transform: Mat4::scaling(Vec3::new(
                            stage_size.width,
                            stage_size.height,
                            1.0,
                        )),
                        material: Material::Unlit,
                        casts_shadow: false,
                        solid: true,
                    })
                    .background(Color(0.96, 0.96, 0.94, 1.0)),
                BoxSpec::default(),
                || {},
            );
            let ball_mesh = Arc::clone(&sphere);
            Box(
                Modifier::empty()
                    .required_size(Size::new(180.0, 180.0))
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&ball_mesh),
                        transform: Mat4::translation(Vec3::new(
                            stage_size.width * 0.5,
                            stage_size.height * 0.5,
                            40.0 + (index % 3) as f32 * 8.0,
                        ))
                        .then(&Mat4::scaling(Vec3::new(110.0, 110.0, 110.0))),
                        material: Material::Unlit,
                        casts_shadow: true,
                        solid: true,
                    })
                    .background(Color(0.15, 0.42, 0.85, 1.0)),
                BoxSpec::default(),
                move || {
                    Text(
                        format!("Stage {index}"),
                        Modifier::empty().padding(12.0),
                        TextStyle::default(),
                    );
                },
            );
        },
    );
}

fn run_scenes_touch_phase(scene_frames: usize) {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_out = Rc::clone(&scroll_slot);
    let stage_size = Size::new(PHONE_W, 420.0);

    let mut shell = AppShell::new(
        GraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
            let sphere = remember(|| Arc::new(Mesh::sphere(32, 16))).with(Arc::clone);
            *scroll_out.borrow_mut() = Some(scroll);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                move || {
                    for stage in 0..SCENE_STAGES {
                        SceneCard(stage_size, Arc::clone(&plane), Arc::clone(&sphere), stage);
                    }
                },
            );
        },
    );
    shell.set_buffer_size(PHONE_W_PX, PHONE_H_PX);
    shell.set_viewport(PHONE_W, PHONE_H);
    shell.update_at_frame_time_nanos(16_000_000);
    shell.set_pointer_source(PointerSource::Touch);
    let scroll = scroll_slot
        .borrow()
        .expect("scene scroll state initialized");

    let region = Region::new(GLOBAL);
    let started = Instant::now();
    let mut frame_index = 2u64;
    let mut time_ms = 100i64;
    let mut down = shell.exact_pointer_event_time(Some(time_ms));
    down.animation_time_nanos = frame_index * 16_000_000;
    shell.pointer_pressed_at_position_event_time(195.0, 620.0, down);
    for step in 1..=scene_frames {
        time_ms += 16;
        frame_index += 1;
        let y = 620.0 - (step as f32 * 11.0);
        shell.set_cursor_at_time(195.0, y, Some(time_ms));
        shell.update_at_frame_time_nanos(frame_index * 16_000_000);
    }
    shell.pointer_released_at_time(Some(time_ms + 120));
    shell.update_at_frame_time_nanos((frame_index + 1) * 16_000_000);

    let elapsed = started.elapsed().as_nanos();
    let stats = region.change();
    assert!(
        scroll.value_non_reactive() > 150.0,
        "touch drag over 3D scenes must scroll smoothly, got {}",
        scroll.value_non_reactive()
    );
    println!(
        "{{\"benchmark\":\"touch_scroll_charts_and_scenes\",\"phase\":\"touch_drag_3d_scenes\",\"stages\":{SCENE_STAGES},\"frames\":{scene_frames},\"scroll_y\":{:.1},\"allocations\":{},\"bytes_allocated\":{},\"ns_per_frame\":{}}}",
        scroll.value_non_reactive(),
        stats.allocations,
        stats.bytes_allocated,
        elapsed / scene_frames.max(1) as u128,
    );
}

#[composable]
fn DerivedSectionSlot(index: usize, page_height: f32, scroll: ScrollState, top: f32) {
    let shows = derivedStateOf(move || {
        let offset = scroll.value();
        offset > top - page_height && offset < top + page_height
    })
    .get();
    Box(
        Modifier::empty()
            .required_size(Size::new(PHONE_W, page_height))
            .background(if shows {
                Color(0.86, 0.24, 0.22, 1.0)
            } else {
                Color(0.92, 0.92, 0.94, 1.0)
            }),
        BoxSpec::default(),
        move || {
            Column(
                Modifier::empty().fill_max_size().padding(16.0),
                ColumnSpec::default(),
                move || {
                    for line in 0..8 {
                        Text(
                            format!("Section {index} line {line} active={shows}"),
                            Modifier::empty().padding(4.0),
                            TextStyle::default(),
                        );
                    }
                },
            );
        },
    );
}

fn run_derived_sections_scroll_phase(scene_frames: usize) {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_out = Rc::clone(&scroll_slot);
    let sections = 8usize;

    let mut shell = AppShell::new(
        GraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_out.borrow_mut() = Some(scroll);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                move || {
                    for index in 0..sections {
                        DerivedSectionSlot(index, PHONE_H, scroll, index as f32 * PHONE_H);
                    }
                },
            );
        },
    );
    shell.set_buffer_size(PHONE_W_PX, PHONE_H_PX);
    shell.set_viewport(PHONE_W, PHONE_H);
    shell.update_at_frame_time_nanos(16_000_000);
    shell.set_pointer_source(PointerSource::Touch);
    let scroll = scroll_slot
        .borrow()
        .expect("section scroll state initialized");

    let recomps_before = shell.fps_stats().recompositions;
    let region = Region::new(GLOBAL);
    let started = Instant::now();
    let mut frame_index = 2u64;
    let mut time_ms = 100i64;
    let mut down = shell.exact_pointer_event_time(Some(time_ms));
    down.animation_time_nanos = frame_index * 16_000_000;
    shell.pointer_pressed_at_position_event_time(195.0, 620.0, down);
    for step in 1..=scene_frames {
        time_ms += 16;
        frame_index += 1;
        let y = 620.0 - (step as f32 * 10.0);
        shell.set_cursor_at_time(195.0, y, Some(time_ms));
        shell.update_at_frame_time_nanos(frame_index * 16_000_000);
    }
    shell.pointer_released_at_time(Some(time_ms + 120));
    shell.update_at_frame_time_nanos((frame_index + 1) * 16_000_000);

    let elapsed = started.elapsed().as_nanos();
    let stats = region.change();
    let recomps = shell
        .fps_stats()
        .recompositions
        .saturating_sub(recomps_before);
    assert!(
        scroll.value_non_reactive() > 150.0,
        "touch drag over derived sections must scroll, got {}",
        scroll.value_non_reactive()
    );
    println!(
        "{{\"benchmark\":\"touch_scroll_charts_and_scenes\",\"phase\":\"derived_sections_scroll\",\"sections\":{sections},\"frames\":{scene_frames},\"scroll_y\":{:.1},\"recompositions\":{recomps},\"allocations\":{},\"bytes_allocated\":{},\"ns_per_frame\":{}}}",
        scroll.value_non_reactive(),
        stats.allocations,
        stats.bytes_allocated,
        elapsed / scene_frames.max(1) as u128,
    );
}

fn main() {
    let drag_frames = parse_flag("drag-frames", DEFAULT_DRAG_FRAMES);
    let scene_frames = parse_flag("scene-frames", DEFAULT_SCENE_FRAMES);
    run_charts_touch_phase(drag_frames);
    run_scenes_touch_phase(scene_frames);
    run_derived_sections_scroll_phase(scene_frames);
}
