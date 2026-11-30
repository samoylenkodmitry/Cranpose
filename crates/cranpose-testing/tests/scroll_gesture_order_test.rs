// Gesture order between a scrolled `Column` and the clickable, toggleable,
// and hoverable content inside it, through the public `AppShell` entry points:
// a drag past touch slop belongs to the scroller (cancelling and exiting the
// child press/hover for both mouse and touch), a tap within slop selects, and
// a stationary-cursor wheel scroll does not synthesize hover events.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, PointerSource, WheelScroll};
use cranpose_core::{location_key, remember};
use cranpose_foundation::{DRAG_THRESHOLD, PointerEventKind};
use cranpose_testing::TestRenderer;
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, Column, ColumnSpec, DrawStyle, Modifier, Path, Point,
    PointerInputScope, ScrollState, Size, Spacer, Stroke, composable,
};

struct ScrollItemState {
    scroll: ScrollState,
    toggles: Rc<Cell<u32>>,
    hovered_row: Rc<Cell<Option<usize>>>,
    hover_events: Rc<RefCell<Vec<PointerEventKind>>>,
    chart_hover: Rc<Cell<Option<Point>>>,
    chart_events: Rc<RefCell<Vec<PointerEventKind>>>,
}

fn build_scrolled_shell() -> (AppShell<TestRenderer>, ScrollItemState) {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let toggles = Rc::new(Cell::new(0u32));
    let hovered_row = Rc::new(Cell::new(None::<usize>));
    let hover_events = Rc::new(RefCell::new(Vec::<PointerEventKind>::new()));
    let chart_hover = Rc::new(Cell::new(None::<Point>));
    let chart_events = Rc::new(RefCell::new(Vec::<PointerEventKind>::new()));

    let scroll_out = Rc::clone(&scroll_slot);
    let toggles_in = Rc::clone(&toggles);
    let hovered_in = Rc::clone(&hovered_row);
    let hover_events_in = Rc::clone(&hover_events);
    let chart_hover_in = Rc::clone(&chart_hover);
    let chart_events_in = Rc::clone(&chart_events);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_out.borrow_mut() = Some(scroll);
            ScrolledContent(
                scroll,
                Rc::clone(&toggles_in),
                Rc::clone(&hovered_in),
                Rc::clone(&hover_events_in),
                Rc::clone(&chart_hover_in),
                Rc::clone(&chart_events_in),
            );
        },
    );
    shell.set_viewport(320.0, 240.0);
    shell.set_buffer_size(320, 240);
    shell.update_at_frame_time_nanos(16_000_000);
    let scroll = scroll_slot
        .borrow()
        .expect("scrolled column should initialize ScrollState");
    (
        shell,
        ScrollItemState {
            scroll,
            toggles,
            hovered_row,
            hover_events,
            chart_hover,
            chart_events,
        },
    )
}

#[composable]
fn ScrolledContent(
    scroll: ScrollState,
    toggles: Rc<Cell<u32>>,
    hovered_row: Rc<Cell<Option<usize>>>,
    hover_events: Rc<RefCell<Vec<PointerEventKind>>>,
    chart_hover: Rc<Cell<Option<Point>>>,
    chart_events: Rc<RefCell<Vec<PointerEventKind>>>,
) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || {
            let chart_hover = Rc::clone(&chart_hover);
            let chart_events = Rc::clone(&chart_events);
            Box(
                Modifier::empty()
                    .size(Size::new(300.0, 100.0))
                    .pointer_input((), move |scope: PointerInputScope| {
                        let chart_hover = Rc::clone(&chart_hover);
                        let chart_events = Rc::clone(&chart_events);
                        async move {
                            scope
                                .await_pointer_event_scope(|events| async move {
                                    loop {
                                        let event = events.await_pointer_event().await;
                                        chart_events.borrow_mut().push(event.kind);
                                        match event.kind {
                                            PointerEventKind::Enter
                                            | PointerEventKind::Move
                                            | PointerEventKind::Down => {
                                                chart_hover.set(Some(event.position));
                                            }
                                            PointerEventKind::Exit => chart_hover.set(None),
                                            _ => {}
                                        }
                                    }
                                })
                                .await;
                        }
                    }),
                BoxSpec::default(),
                || {},
            );

            for row in 0..8usize {
                let toggles = Rc::clone(&toggles);
                let hovered_row = Rc::clone(&hovered_row);
                let hover_events = Rc::clone(&hover_events);
                Box(
                    Modifier::empty()
                        .size(Size::new(300.0, 40.0))
                        .pointer_input(row, move |scope: PointerInputScope| {
                            let hovered_row = Rc::clone(&hovered_row);
                            let hover_events = Rc::clone(&hover_events);
                            async move {
                                scope
                                    .await_pointer_event_scope(|events| async move {
                                        loop {
                                            let event = events.await_pointer_event().await;
                                            hover_events.borrow_mut().push(event.kind);
                                            match event.kind {
                                                PointerEventKind::Enter
                                                | PointerEventKind::Move
                                                | PointerEventKind::Down => {
                                                    hovered_row.set(Some(row));
                                                }
                                                PointerEventKind::Exit
                                                    if hovered_row.get() == Some(row) =>
                                                {
                                                    hovered_row.set(None);
                                                }
                                                _ => {}
                                            }
                                        }
                                    })
                                    .await;
                            }
                        }),
                    BoxSpec::default(),
                    move || {
                        let toggles = Rc::clone(&toggles);
                        Box(
                            Modifier::empty().size(Size::new(300.0, 40.0)).toggleable(
                                false,
                                None,
                                None,
                                move |_| toggles.set(toggles.get() + 1),
                            ),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            }
            Spacer(Modifier::empty().size(Size::new(10.0, 900.0)));
        },
    );
}

#[test]
fn mouse_drag_past_slop_on_toggleable_item_scrolls_and_cancels_item() {
    let (mut shell, state) = build_scrolled_shell();
    let (x, start_y) = (120.0, 160.0);

    shell.set_pointer_source(PointerSource::Mouse);
    shell.set_cursor_at_time(x, start_y, Some(100));
    shell.pointer_pressed_at_time(Some(100));
    assert_eq!(state.hovered_row.get(), Some(1));

    // Drag up past touch slop in steps, then release.
    for step in 1..=5 {
        let y = start_y - step as f32 * 10.0;
        shell.set_cursor_at_time(x, y, Some(100 + step * 16));
    }
    shell.pointer_released_at_position_time(x, start_y - 50.0, Some(196));
    shell.update_at_frame_time_nanos(32_000_000);

    assert!(
        state.scroll.value_non_reactive() > 30.0,
        "vertical drag past slop must scroll, got {}",
        state.scroll.value_non_reactive()
    );
    assert_eq!(
        state.toggles.get(),
        0,
        "drag past slop must not toggle the item"
    );
    assert_eq!(
        state.hovered_row.get(),
        None,
        "scroller claiming the drag must exit row hover so it does not stay stuck"
    );
    assert!(
        state
            .hover_events
            .borrow()
            .contains(&PointerEventKind::Cancel),
        "row must receive Cancel when scroller claims the drag"
    );
    let moves_after_cancel = state
        .hover_events
        .borrow()
        .iter()
        .skip_while(|&&kind| kind != PointerEventKind::Cancel)
        .filter(|&&kind| kind == PointerEventKind::Move)
        .count();
    assert_eq!(
        moves_after_cancel, 0,
        "child must stop receiving Move events once scroller claims the drag"
    );
}

#[test]
fn touch_drag_past_slop_on_toggleable_item_scrolls_without_selecting() {
    let (mut shell, state) = build_scrolled_shell();
    let (x, start_y) = (120.0, 160.0);

    shell.set_pointer_source(PointerSource::Touch);
    shell.pointer_pressed_at_position(x, start_y);
    for step in 1..=5 {
        let y = start_y - step as f32 * 10.0;
        shell.set_cursor_at_time(x, y, Some(100 + step * 16));
    }
    shell.pointer_released_at_position_time(x, start_y - 50.0, Some(196));
    shell.update_at_frame_time_nanos(32_000_000);

    assert!(
        state.scroll.value_non_reactive() > 30.0,
        "touch drag past slop must scroll"
    );
    assert_eq!(
        state.toggles.get(),
        0,
        "touch drag past slop must not select the item"
    );
    assert_eq!(
        state.hovered_row.get(),
        None,
        "touch drag claimed by scroller must clear row hover set on Down"
    );
}

#[test]
fn drag_past_slop_starting_on_chart_scrolls_and_clears_chart_hover() {
    for source in [PointerSource::Mouse, PointerSource::Touch] {
        let (mut shell, state) = build_scrolled_shell();
        let (x, start_y) = (120.0, 60.0);

        shell.set_pointer_source(source);
        if source == PointerSource::Mouse {
            shell.set_cursor_at_time(x, start_y, Some(100));
            shell.pointer_pressed_at_time(Some(100));
        } else {
            shell.pointer_pressed_at_position(x, start_y);
        }
        assert!(
            state.chart_hover.get().is_some(),
            "press on chart initially reads pointer position"
        );

        for step in 1..=5 {
            let y = start_y - step as f32 * 10.0;
            shell.set_cursor_at_time(x, y, Some(100 + step * 16));
        }
        shell.pointer_released_at_position_time(x, start_y - 50.0, Some(196));
        shell.update_at_frame_time_nanos(32_000_000);

        assert!(
            state.scroll.value_non_reactive() > 30.0,
            "{source:?} drag starting on chart must scroll"
        );
        assert_eq!(
            state.chart_hover.get(),
            None,
            "{source:?} drag claimed by scroller must clear chart hover readout"
        );
        let moves_after_cancel = state
            .chart_events
            .borrow()
            .iter()
            .skip_while(|&&kind| kind != PointerEventKind::Cancel)
            .filter(|&&kind| kind == PointerEventKind::Move)
            .count();
        assert_eq!(
            moves_after_cancel, 0,
            "{source:?} chart must not keep updating during drag scroll"
        );
    }
}

#[test]
fn tap_within_touch_slop_selects_item_without_scrolling() {
    for source in [PointerSource::Mouse, PointerSource::Touch] {
        let (mut shell, state) = build_scrolled_shell();
        let (x, y) = (120.0, 160.0);

        shell.set_pointer_source(source);
        if source == PointerSource::Mouse {
            shell.set_cursor_at_time(x, y, Some(100));
            shell.pointer_pressed_at_time(Some(100));
        } else {
            shell.pointer_pressed_at_position(x, y);
        }
        let drift = (DRAG_THRESHOLD * 0.5).floor();
        shell.set_cursor_at_time(x, y - drift, Some(116));
        shell.pointer_released_at_position_time(x, y - drift, Some(132));
        shell.update_at_frame_time_nanos(32_000_000);

        assert_eq!(
            state.toggles.get(),
            1,
            "{source:?} tap within touch slop must select the item"
        );
        assert_eq!(
            state.scroll.value_non_reactive(),
            0.0,
            "{source:?} tap within touch slop must not scroll"
        );
    }
}

#[test]
fn wheel_scrolled_at_scrolls_without_synthesizing_hover_events() {
    let (mut shell, state) = build_scrolled_shell();

    for step in 0..8 {
        let consumed = shell.wheel_scrolled_at(
            120.0,
            160.0,
            WheelScroll::new(Point::new(0.0, -45.0), 100 + step * 16),
        );
        assert!(
            consumed,
            "wheel scroll step {step} should scroll the column"
        );
        shell.update_at_frame_time_nanos((step + 2) * 16_000_000);
    }

    assert!(
        state.scroll.value_non_reactive() > 200.0,
        "wheel scroll must advance scroll offset, got {}",
        state.scroll.value_non_reactive()
    );
    let is_hover_or_move = |kind: &PointerEventKind| {
        matches!(
            kind,
            PointerEventKind::Enter | PointerEventKind::Move | PointerEventKind::Exit
        )
    };
    assert!(
        !state.hover_events.borrow().iter().any(is_hover_or_move),
        "stationary-cursor wheel scroll must not synthesize row Enter/Move/Exit: {:?}",
        state.hover_events.borrow()
    );
    assert!(
        !state.chart_events.borrow().iter().any(is_hover_or_move),
        "stationary-cursor wheel scroll must not synthesize chart Enter/Move/Exit: {:?}",
        state.chart_events.borrow()
    );
    assert_eq!(state.hovered_row.get(), None);
    assert_eq!(state.chart_hover.get(), None);
}

#[test]
fn wheel_scroll_clears_stale_hover_on_start_and_refreshes_once_on_settle() {
    let (mut shell, state) = build_scrolled_shell();
    let (x, y) = (120.0, 160.0);

    // Hover Row 1 (y = 140..180) before scrolling.
    shell.set_cursor_at_time(x, y, Some(16));
    shell.update_at_frame_time_nanos(32_000_000);
    assert_eq!(
        state.hovered_row.get(),
        Some(1),
        "initial cursor placement must hover Row 1"
    );
    state.hover_events.borrow_mut().clear();

    // Scroll down 160 dp across 4 wheel steps spaced 16 ms apart so Row 5
    // (y = 300..340) moves under the stationary cursor at y = 160.
    for step in 0..4u64 {
        let consumed = shell.wheel_scrolled_at(
            x,
            y,
            WheelScroll::new(Point::new(0.0, -40.0), 48 + step * 16),
        );
        assert!(consumed, "wheel scroll step {step} must scroll");
        shell.update_at_frame_time_nanos((step + 3) * 16_000_000);
    }

    assert!(
        (state.scroll.value_non_reactive() - 160.0).abs() < 1.0,
        "expected scroll offset ~160 dp, got {}",
        state.scroll.value_non_reactive()
    );
    assert_eq!(
        state.hovered_row.get(),
        None,
        "stale hover on Row 1 must end as soon as wheel scroll starts"
    );
    let hover_kinds = || -> Vec<PointerEventKind> {
        state
            .hover_events
            .borrow()
            .iter()
            .copied()
            .filter(|kind| {
                matches!(
                    kind,
                    PointerEventKind::Enter | PointerEventKind::Move | PointerEventKind::Exit
                )
            })
            .collect()
    };
    assert_eq!(
        hover_kinds(),
        vec![PointerEventKind::Exit],
        "wheel scroll must send Exit once on start and zero hover events per wheel step"
    );
    assert!(
        shell.frame_schedule().next_deadline.is_some(),
        "shell must schedule a settle wake to refresh hover after scrolling stops"
    );

    // Still inside the quiet settle window: hover stays clear.
    shell.update_at_frame_time_nanos(140_000_000);
    assert_eq!(
        state.hovered_row.get(),
        None,
        "hover must wait until wheel scroll settles"
    );

    // Once the settle window elapses, one hit-test refreshes hover onto Row 5.
    state.hover_events.borrow_mut().clear();
    shell.update_at_frame_time_nanos(300_000_000);
    assert_eq!(
        state.hovered_row.get(),
        Some(5),
        "after wheel scroll settles, stationary pointer must hover the newly scrolled-in Row 5"
    );
    assert_eq!(
        hover_kinds(),
        vec![PointerEventKind::Enter],
        "settle must deliver Enter once with no synthetic Move"
    );

    // Further idle updates send no extra hover events.
    state.hover_events.borrow_mut().clear();
    shell.update_at_frame_time_nanos(500_000_000);
    assert!(
        state.hover_events.borrow().is_empty(),
        "settled hover must stay quiet on subsequent frames: {:?}",
        state.hover_events.borrow()
    );
}

#[test]
fn clickable_does_not_fire_on_release_after_child_consumes_move() {
    let clicks = Rc::new(Cell::new(0u32));
    let clicks_in = Rc::clone(&clicks);
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let clicks = Rc::clone(&clicks_in);
            Box(
                Modifier::empty()
                    .size(Size::new(200.0, 80.0))
                    .clickable(move |_| clicks.set(clicks.get() + 1)),
                BoxSpec::default(),
                move || {
                    Box(
                        Modifier::empty()
                            .size(Size::new(200.0, 80.0))
                            .pointer_input((), move |scope: PointerInputScope| async move {
                                scope
                                    .await_pointer_event_scope(|events| async move {
                                        loop {
                                            let event = events.await_pointer_event().await;
                                            if event.kind == PointerEventKind::Move {
                                                event.consume();
                                            }
                                        }
                                    })
                                    .await;
                            }),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
    );
    shell.set_viewport(300.0, 200.0);
    shell.set_buffer_size(300, 200);
    shell.update_at_frame_time_nanos(16_000_000);

    // Move within touch slop, consumed by child; unconsumed Up must NOT click.
    shell.set_cursor_at_time(50.0, 40.0, Some(100));
    shell.pointer_pressed_at_time(Some(100));
    shell.set_cursor_at_time(52.0, 40.0, Some(116));
    shell.pointer_released_at_position_time(52.0, 40.0, Some(132));
    shell.update_at_frame_time_nanos(32_000_000);

    assert_eq!(
        clicks.get(),
        0,
        "a consumed Move must cancel the clickable press rather than resetting it to Idle"
    );
}

#[test]
fn wheel_scroll_over_charts_runs_no_canvas_closures_again() {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let canvas_draws = Rc::new(Cell::new(0u32));
    let scroll_out = Rc::clone(&scroll_slot);
    let draws_in = Rc::clone(&canvas_draws);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_out.borrow_mut() = Some(scroll);
            let draws = Rc::clone(&draws_in);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                move || {
                    for card in 0..8usize {
                        let draws = Rc::clone(&draws);
                        Canvas(
                            Modifier::empty().size(Size::new(300.0, 120.0)),
                            move |scope| {
                                draws.set(draws.get() + 1);
                                let mut line = Path::new();
                                line.move_to(Point::new(0.0, 60.0));
                                for step in 1..40usize {
                                    let x = step as f32 * 7.5;
                                    let y = 30.0 + ((step + card) % 7) as f32 * 8.0;
                                    line.line_to(Point::new(x, y));
                                }
                                scope.draw_path(
                                    &line,
                                    Brush::solid(Color(0.2, 0.5, 0.9, 0.5)),
                                    DrawStyle::Stroke(Stroke::new(2.0)),
                                );
                            },
                        );
                    }
                },
            );
        },
    );
    shell.set_viewport(320.0, 240.0);
    shell.set_buffer_size(320, 240);
    shell.update_at_frame_time_nanos(16_000_000);
    let scroll = scroll_slot.borrow().expect("scroll state initialized");
    let draws_after_first_frame = canvas_draws.get();
    assert!(
        draws_after_first_frame > 0,
        "initial frame must draw the charts"
    );

    for step in 0..12u64 {
        let consumed = shell.wheel_scrolled_at(
            150.0,
            120.0,
            WheelScroll::new(Point::new(0.0, -40.0), 100 + step * 16),
        );
        assert!(consumed, "wheel scroll step {step} must scroll");
        shell.update_at_frame_time_nanos((step + 2) * 16_000_000);
    }

    assert!(
        scroll.value_non_reactive() > 300.0,
        "column must scroll across charts, got {}",
        scroll.value_non_reactive()
    );
    assert_eq!(
        canvas_draws.get(),
        draws_after_first_frame,
        "scrolling unchanged charts must not re-run Canvas draw closures"
    );
}
