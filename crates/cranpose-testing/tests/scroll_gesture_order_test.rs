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
use cranpose_foundation::{DRAG_THRESHOLD, PointerEventKind, TAP_INDICATION_DELAY_NANOS};
use cranpose_testing::TestRenderer;
use cranpose_ui::{
    Box, BoxSpec, Brush, Canvas, Color, Column, ColumnSpec, DrawStyle, Interaction, Modifier,
    MutableInteractionSource, Path, Point, PointerInputScope, PressInteraction, ScrollState, Size,
    Spacer, Stroke, composable, rememberMutableInteractionSource,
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

fn track_chart_hover(
    modifier: Modifier,
    chart_hover: Rc<Cell<Option<Point>>>,
    chart_events: Rc<RefCell<Vec<PointerEventKind>>>,
) -> Modifier {
    modifier.pointer_input((), move |scope: PointerInputScope| {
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
                            | PointerEventKind::Down => chart_hover.set(Some(event.position)),
                            PointerEventKind::Exit | PointerEventKind::Cancel => {
                                chart_hover.set(None);
                            }
                            _ => {}
                        }
                    }
                })
                .await;
        }
    })
}

fn track_row_hover(
    modifier: Modifier,
    row: usize,
    hovered_row: Rc<Cell<Option<usize>>>,
    hover_events: Rc<RefCell<Vec<PointerEventKind>>>,
) -> Modifier {
    modifier.pointer_input(row, move |scope: PointerInputScope| {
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
                            | PointerEventKind::Down => hovered_row.set(Some(row)),
                            PointerEventKind::Exit | PointerEventKind::Cancel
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
    })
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
            Box(
                track_chart_hover(
                    Modifier::empty().size(Size::new(300.0, 100.0)),
                    Rc::clone(&chart_hover),
                    Rc::clone(&chart_events),
                ),
                BoxSpec::default(),
                || {},
            );

            for row in 0..8usize {
                let toggles = Rc::clone(&toggles);
                Box(
                    track_row_hover(
                        Modifier::empty().size(Size::new(300.0, 40.0)),
                        row,
                        Rc::clone(&hovered_row),
                        Rc::clone(&hover_events),
                    ),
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
        "touch drag claimed by scroller must cancel row press state set on Down"
    );
    assert!(
        state
            .hover_events
            .borrow()
            .contains(&PointerEventKind::Cancel),
        "touch drag claimed by scroller must deliver Cancel to the child row"
    );
    assert!(
        !state
            .hover_events
            .borrow()
            .iter()
            .any(|kind| matches!(kind, PointerEventKind::Enter | PointerEventKind::Exit)),
        "touch pointer must never send Enter or Exit: {:?}",
        state.hover_events.borrow()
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
        if source == PointerSource::Touch {
            assert!(
                !state
                    .chart_events
                    .borrow()
                    .iter()
                    .any(|kind| matches!(kind, PointerEventKind::Enter | PointerEventKind::Exit)),
                "touch pointer on chart must never send Enter or Exit: {:?}",
                state.chart_events.borrow()
            );
        } else {
            assert!(
                state
                    .chart_events
                    .borrow()
                    .contains(&PointerEventKind::Exit),
                "mouse drag claimed by scroller must send Exit to hovered chart"
            );
        }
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

#[test]
fn touch_never_sends_hover_enter_or_exit_while_mouse_and_stylus_do() {
    let seen: Rc<RefCell<Vec<(PointerEventKind, PointerSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let hover_source_slot: Rc<RefCell<Option<MutableInteractionSource>>> =
        Rc::new(RefCell::new(None));
    let seen_in = Rc::clone(&seen);
    let hover_slot_in = Rc::clone(&hover_source_slot);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let hover_source = rememberMutableInteractionSource();
            *hover_slot_in.borrow_mut() = Some(hover_source);
            let seen = Rc::clone(&seen_in);
            Box(
                Modifier::empty()
                    .size(Size::new(200.0, 120.0))
                    .hoverable(hover_source, true)
                    .pointer_input((), move |scope: PointerInputScope| {
                        let seen = Rc::clone(&seen);
                        async move {
                            scope
                                .await_pointer_event_scope(|events| async move {
                                    loop {
                                        let event = events.await_pointer_event().await;
                                        seen.borrow_mut().push((event.kind, event.source));
                                    }
                                })
                                .await;
                        }
                    }),
                BoxSpec::default(),
                || {},
            );
        },
    );
    shell.set_viewport(320.0, 240.0);
    shell.set_buffer_size(320, 240);
    shell.update_at_frame_time_nanos(16_000_000);
    let hover_source = hover_source_slot
        .borrow()
        .expect("hover interaction source initialized");
    let hovered = hover_source.collectIsHoveredAsState();

    // Pure touch cursor move, press, drag, release and cancel send zero Enter/Exit.
    shell.set_pointer_source(PointerSource::Touch);
    shell.set_cursor_at_time(80.0, 60.0, Some(10));
    shell.pointer_pressed_at_position(80.0, 60.0);
    shell.set_cursor_at_time(90.0, 60.0, Some(26));
    shell.pointer_released_at_position_time(90.0, 60.0, Some(42));
    shell.cancel_gesture();
    assert!(!hovered.get(), "touch must never mark hoverable as hovered");
    assert!(
        !seen
            .borrow()
            .iter()
            .any(|(kind, _)| matches!(kind, PointerEventKind::Enter | PointerEventKind::Exit)),
        "touch must never deliver Enter or Exit: {:?}",
        seen.borrow()
    );

    // Mouse hover enters and a subsequent touch press exits with Mouse source, never Touch.
    seen.borrow_mut().clear();
    shell.set_pointer_source(PointerSource::Mouse);
    shell.set_cursor_at_time(80.0, 60.0, Some(60));
    assert!(hovered.get(), "mouse must hover the target");
    shell.set_pointer_source(PointerSource::Touch);
    shell.pointer_pressed_at_position(80.0, 60.0);
    shell.pointer_released_at_position_time(80.0, 60.0, Some(76));
    assert!(
        !hovered.get(),
        "touch taking over must clear prior mouse hover"
    );
    assert!(
        seen.borrow()
            .contains(&(PointerEventKind::Exit, PointerSource::Mouse)),
        "clearing prior mouse hover must emit Exit with Mouse source: {:?}",
        seen.borrow()
    );
    assert!(
        !seen
            .borrow()
            .iter()
            .any(|(kind, src)| *src == PointerSource::Touch
                && matches!(kind, PointerEventKind::Enter | PointerEventKind::Exit)),
        "touch must never emit Enter or Exit even after mouse hover: {:?}",
        seen.borrow()
    );

    // Stylus hovers and exits normally.
    seen.borrow_mut().clear();
    shell.set_pointer_source(PointerSource::Stylus);
    shell.set_cursor_at_time(80.0, 60.0, Some(100));
    assert!(hovered.get(), "stylus must hover the target");
    shell.set_cursor_at_time(260.0, 200.0, Some(116));
    assert!(!hovered.get(), "stylus moving off target must end hover");
    assert!(
        seen.borrow()
            .contains(&(PointerEventKind::Enter, PointerSource::Stylus))
            && seen
                .borrow()
                .contains(&(PointerEventKind::Exit, PointerSource::Stylus)),
        "stylus must receive Enter and Exit: {:?}",
        seen.borrow()
    );
}

struct TapDelayShellState {
    scroll: ScrollState,
    inside_source: MutableInteractionSource,
    outside_source: MutableInteractionSource,
    inside_clicks: Rc<Cell<u32>>,
    outside_clicks: Rc<Cell<u32>>,
}

fn build_tap_delay_shell() -> (AppShell<TestRenderer>, TapDelayShellState) {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let inside_source_slot: Rc<RefCell<Option<MutableInteractionSource>>> =
        Rc::new(RefCell::new(None));
    let outside_source_slot: Rc<RefCell<Option<MutableInteractionSource>>> =
        Rc::new(RefCell::new(None));
    let inside_clicks = Rc::new(Cell::new(0u32));
    let outside_clicks = Rc::new(Cell::new(0u32));

    let scroll_out = Rc::clone(&scroll_slot);
    let inside_source_out = Rc::clone(&inside_source_slot);
    let outside_source_out = Rc::clone(&outside_source_slot);
    let inside_clicks_in = Rc::clone(&inside_clicks);
    let outside_clicks_in = Rc::clone(&outside_clicks);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_out.borrow_mut() = Some(scroll);
            let inside_source = rememberMutableInteractionSource();
            *inside_source_out.borrow_mut() = Some(inside_source);
            let outside_source = rememberMutableInteractionSource();
            *outside_source_out.borrow_mut() = Some(outside_source);

            let inside_clicks = Rc::clone(&inside_clicks_in);
            let outside_clicks = Rc::clone(&outside_clicks_in);
            Column(
                Modifier::empty().fill_max_size(),
                ColumnSpec::default(),
                move || {
                    let outside_clicks = Rc::clone(&outside_clicks);
                    Box(
                        Modifier::empty()
                            .size(Size::new(300.0, 60.0))
                            .background(Color(0.2, 0.2, 0.2, 1.0))
                            .press_interaction_source(outside_source)
                            .clickable(move |_| outside_clicks.set(outside_clicks.get() + 1)),
                        BoxSpec::default(),
                        || {},
                    );
                    let inside_clicks = Rc::clone(&inside_clicks);
                    Column(
                        Modifier::empty()
                            .size(Size::new(300.0, 180.0))
                            .vertical_scroll(scroll, false),
                        ColumnSpec::default(),
                        move || {
                            let inside_clicks = Rc::clone(&inside_clicks);
                            Box(
                                Modifier::empty()
                                    .size(Size::new(300.0, 80.0))
                                    .background(Color(0.2, 0.2, 0.2, 1.0))
                                    .press_interaction_source(inside_source)
                                    .clickable(move |_| inside_clicks.set(inside_clicks.get() + 1)),
                                BoxSpec::default(),
                                || {},
                            );
                            Spacer(Modifier::empty().size(Size::new(10.0, 600.0)));
                        },
                    );
                },
            );
        },
    );
    shell.set_viewport(320.0, 240.0);
    shell.set_buffer_size(320, 240);
    shell.update_at_frame_time_nanos(16_000_000);

    let scroll = scroll_slot.borrow().expect("scroll state initialized");
    let inside_source = inside_source_slot
        .borrow()
        .expect("inside interaction source initialized");
    let outside_source = outside_source_slot
        .borrow()
        .expect("outside interaction source initialized");
    (
        shell,
        TapDelayShellState {
            scroll,
            inside_source,
            outside_source,
            inside_clicks,
            outside_clicks,
        },
    )
}

#[test]
fn clickable_and_press_source_inside_scroll_delay_indication_by_tap_delay() {
    let (
        mut shell,
        TapDelayShellState {
            scroll,
            inside_source,
            outside_source,
            inside_clicks,
            outside_clicks,
        },
    ) = build_tap_delay_shell();
    let inside_pressed = inside_source.collectIsPressedAsState();
    let inside_last = inside_source.collectLastInteractionAsState();
    let outside_pressed = outside_source.collectIsPressedAsState();

    // Outside a scrollable container, press shows immediately on Down.
    shell.set_pointer_source(PointerSource::Touch);
    shell.pointer_pressed_at_position(100.0, 30.0);
    assert!(
        outside_pressed.get(),
        "press outside a scrollable container must emit immediately"
    );
    shell.pointer_released_at_position_time(100.0, 30.0, Some(32));
    assert_eq!(outside_clicks.get(), 1);
    assert!(!outside_pressed.get());

    // Inside a scrollable container, a drag past slop before TAP_INDICATION_DELAY_NANOS
    // scrolls without emitting any PressInteraction.
    let down_at = |shell: &AppShell<TestRenderer>, nanos: u64| {
        let mut time = shell.exact_pointer_event_time(i64::try_from(nanos / 1_000_000).ok());
        time.animation_time_nanos = nanos;
        time
    };
    shell.pointer_pressed_at_position_event_time(100.0, 100.0, down_at(&shell, 100_000_000));
    assert!(
        !inside_pressed.get(),
        "press inside a scrollable container must wait for TapIndicationDelay"
    );
    assert_eq!(inside_last.get(), None);
    shell.update_at_frame_time_nanos(148_000_000);
    assert!(
        !inside_pressed.get(),
        "press must stay hidden before TapIndicationDelay expires"
    );
    for step in 1..=5 {
        shell.set_cursor_at_time(100.0, 100.0 - step as f32 * 10.0, Some(150 + step * 16));
    }
    shell.pointer_released_at_position_time(100.0, 50.0, Some(240));
    shell.update_at_frame_time_nanos(300_000_000);
    assert!(scroll.value_non_reactive() > 30.0, "drag must scroll");
    assert_eq!(inside_clicks.get(), 0, "scroll must not click");
    assert!(
        inside_last.get().is_none(),
        "scroll before TapIndicationDelay must emit zero PressInteraction: {:?}",
        inside_last.get()
    );

    // Scroll back to top so the clickable box is at y=60..140 again.
    scroll.dispatch_raw_delta(-scroll.value_non_reactive());
    assert!(
        scroll.value_non_reactive().abs() < 0.01,
        "scroll must return to 0, got {}",
        scroll.value_non_reactive()
    );
    shell.update_at_frame_time_nanos(316_000_000);

    // Holding still past Down + TAP_INDICATION_DELAY_NANOS shows the press, and releasing clicks.
    shell.pointer_pressed_at_position_event_time(100.0, 100.0, down_at(&shell, 400_000_000));
    shell.update_at_frame_time_nanos(400_000_000 + TAP_INDICATION_DELAY_NANOS / 2);
    assert!(!inside_pressed.get(), "still pending halfway through delay");
    shell.update_at_frame_time_nanos(400_000_000 + TAP_INDICATION_DELAY_NANOS);
    assert!(
        inside_pressed.get(),
        "press must show once TapIndicationDelay elapses from Down"
    );
    shell.pointer_released_at_position_time(100.0, 100.0, Some(520));
    assert_eq!(inside_clicks.get(), 1);
    assert!(!inside_pressed.get());

    // A late first frame (150 ms after Down) shows the press on that first frame.
    shell.pointer_pressed_at_position_event_time(100.0, 100.0, down_at(&shell, 600_000_000));
    assert!(!inside_pressed.get());
    shell.update_at_frame_time_nanos(600_000_000 + TAP_INDICATION_DELAY_NANOS + 50_000_000);
    assert!(
        inside_pressed.get(),
        "late first frame past Down + TapIndicationDelay must emit press immediately"
    );
    shell.pointer_released_at_position_time(100.0, 100.0, Some(770));
    assert_eq!(inside_clicks.get(), 2);
    assert!(!inside_pressed.get());

    // A quick tap shorter than TAP_INDICATION_DELAY_NANOS still clicks and emits press+release.
    shell.pointer_pressed_at_position_event_time(100.0, 100.0, down_at(&shell, 800_000_000));
    assert!(!inside_pressed.get());
    shell.pointer_released_at_position_time(100.0, 100.0, Some(820));
    assert_eq!(inside_clicks.get(), 3);
    assert!(!inside_pressed.get());
    assert!(matches!(
        inside_last.get(),
        Some(Interaction::Press(PressInteraction::Release(_)))
    ));
}

#[cranpose_ui::composable]
fn button_strip(modifier: Modifier, source: MutableInteractionSource) {
    cranpose_ui::Button(
        modifier.size(Size::new(300.0, 60.0)),
        cranpose_ui::ButtonSpec::new().interaction_source(source),
        || {},
        || {},
    );
}

#[test]
fn scroll_without_gestures_does_not_delay_child_press_and_button_uses_shared_delay() {
    let slots: Rc<RefCell<[Option<MutableInteractionSource>; 3]>> =
        Rc::new(RefCell::new([None, None, None]));
    let out = Rc::clone(&slots);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let v_scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let h_scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let s_scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let sources = [
                rememberMutableInteractionSource(),
                rememberMutableInteractionSource(),
                rememberMutableInteractionSource(),
            ];
            *out.borrow_mut() = sources.map(Some);
            Column(
                Modifier::empty().fill_max_size(),
                ColumnSpec::default(),
                move || {
                    Column(
                        Modifier::empty()
                            .size(Size::new(300.0, 60.0))
                            .vertical_scroll_without_gestures(v_scroll, false),
                        ColumnSpec::default(),
                        move || button_strip(Modifier::empty(), sources[0]),
                    );
                    cranpose_ui::Row(
                        Modifier::empty()
                            .size(Size::new(300.0, 60.0))
                            .horizontal_scroll_without_gestures(h_scroll, false),
                        cranpose_ui::RowSpec::default(),
                        move || button_strip(Modifier::empty(), sources[1]),
                    );
                    Column(
                        Modifier::empty()
                            .size(Size::new(300.0, 60.0))
                            .vertical_scroll(s_scroll, false),
                        ColumnSpec::default(),
                        move || button_strip(Modifier::empty(), sources[2]),
                    );
                },
            );
        },
    );
    shell.set_viewport(320.0, 240.0);
    shell.set_buffer_size(320, 240);
    shell.update_at_frame_time_nanos(16_000_000);

    let [v_pressed, h_pressed, s_pressed] = slots
        .borrow()
        .map(|slot| slot.unwrap().collectIsPressedAsState());

    shell.set_pointer_source(PointerSource::Touch);
    shell.pointer_pressed_at_position(100.0, 30.0);
    assert!(
        v_pressed.get(),
        "vertical_scroll_without_gestures must not delay child press"
    );
    shell.pointer_released();

    shell.pointer_pressed_at_position(100.0, 90.0);
    assert!(
        h_pressed.get(),
        "horizontal_scroll_without_gestures must not delay child press"
    );
    shell.pointer_released();

    let mut down = shell.exact_pointer_event_time(Some(100));
    down.animation_time_nanos = 100_000_000;
    shell.pointer_pressed_at_position_event_time(100.0, 150.0, down);
    assert!(
        !s_pressed.get(),
        "Button inside vertical_scroll must delay touch press"
    );
    shell.update_at_frame_time_nanos(250_000_000);
    assert!(
        s_pressed.get(),
        "Button with interaction_source must emit press on late first frame at Down + 150 ms"
    );
    shell.pointer_released();
    assert!(!s_pressed.get());

    shell.set_pointer_source(PointerSource::Mouse);
    shell.pointer_pressed_at_position(100.0, 150.0);
    assert!(
        s_pressed.get(),
        "mouse press on a Button inside vertical_scroll must show immediately"
    );
    shell.pointer_released();
}

#[test]
fn slight_horizontal_jitter_does_not_lock_out_vertical_scroll() {
    let (mut shell, state) = build_scrolled_shell();
    let (x, start_y) = (120.0, 160.0);

    shell.set_pointer_source(PointerSource::Touch);
    shell.pointer_pressed_at_position(x, start_y);
    // Curved thumb jitter (+12,+6 reversing through +16,-4) before scrolling up.
    for (idx, (dx, dy)) in [
        (4.0, 2.0),
        (8.0, 4.0),
        (12.0, 6.0),
        (14.0, 1.0),
        (16.0, -4.0),
        (18.0, -9.0),
        (20.0, -14.0),
        (22.0, -19.0),
        (24.0, -24.0),
        (28.0, -80.0),
    ]
    .into_iter()
    .enumerate()
    {
        shell.set_cursor_at_time(x + dx, start_y + dy, Some(116 + idx as i64 * 16));
    }
    shell.pointer_released_at_position_time(x + 28.0, start_y - 80.0, Some(280));
    shell.update_at_frame_time_nanos(32_000_000);

    assert!(
        state.scroll.value_non_reactive() > 40.0,
        "slight horizontal thumb jitter must not lock vertical scroll out, got {}",
        state.scroll.value_non_reactive()
    );
    assert_eq!(
        state.toggles.get(),
        0,
        "vertical scroll after slight horizontal jitter must not toggle the item"
    );
}

fn layer_draws_solid_color(
    layer: cranpose_render_common::scene_store::LayerRef<'_>,
    expected: Color,
) -> bool {
    use cranpose_render_common::scene_store::ItemRef;
    use cranpose_ui_graphics::DrawPrimitive;

    let matches = |primitive: &DrawPrimitive| {
        matches!(
            primitive,
            DrawPrimitive::Rect { brush: Brush::Solid(color), .. }
                | DrawPrimitive::RoundRect { brush: Brush::Solid(color), .. }
                if *color == expected
        )
    };
    for item in layer.items() {
        let hit = match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                layer_draws_solid_color(child, expected)
            }
            ItemRef::Draw(draw) => matches(&draw.primitive),
            ItemRef::Shape(shape) => shape.primitives().any(|p| matches(&p)),
            ItemRef::Run(run) => run
                .recording
                .primitives(run.segments.clone())
                .any(|p| matches(&p)),
            ItemRef::Text(_) => false,
        };
        if hit {
            return true;
        }
    }
    false
}

fn scene_shows_pressed_indication(shell: &AppShell<TestRenderer>) -> bool {
    let pressed = cranpose_ui::Indication::default()
        .pressed()
        .expect("default press indication is visible");
    shell
        .scene()
        .root_layer()
        .is_some_and(|root| layer_draws_solid_color(root, pressed))
}

#[composable]
fn scrolled_white_button(spec: cranpose_ui::ButtonSpec) {
    cranpose_ui::Button(
        Modifier::empty()
            .size(Size::new(300.0, 100.0))
            .background(Color::WHITE),
        spec,
        || {},
        || {},
    );
    Spacer(Modifier::empty().size(Size::new(300.0, 200.0)));
}

fn touch_down_at(shell: &mut AppShell<TestRenderer>, x: f32, y: f32, time_ms: u64) {
    let mut down = shell.exact_pointer_event_time(i64::try_from(time_ms).ok());
    down.animation_time_nanos = time_ms * 1_000_000;
    shell.pointer_pressed_at_position_event_time(x, y, down);
}

#[test]
fn mixed_enabled_and_disabled_scroll_modifiers_keep_button_press_delay() {
    let source_slot: Rc<RefCell<Option<MutableInteractionSource>>> = Rc::new(RefCell::new(None));
    let out = Rc::clone(&source_slot);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let v_scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let h_scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let source = rememberMutableInteractionSource();
            *out.borrow_mut() = Some(source);
            Column(
                Modifier::empty()
                    .size(Size::new(300.0, 120.0))
                    .vertical_scroll(v_scroll, false)
                    .horizontal_scroll_without_gestures(h_scroll, false),
                ColumnSpec::default(),
                move || {
                    scrolled_white_button(
                        cranpose_ui::ButtonSpec::new().interaction_source(source),
                    );
                },
            );
        },
    );
    shell.set_viewport(320.0, 140.0);
    shell.set_buffer_size(320, 140);
    shell.update_at_frame_time_nanos(16_000_000);

    let pressed = source_slot.borrow().unwrap().collectIsPressedAsState();
    shell.set_pointer_source(PointerSource::Touch);
    touch_down_at(&mut shell, 100.0, 50.0, 100);
    shell.update_at_frame_time_nanos(100_000_000 + TAP_INDICATION_DELAY_NANOS / 2);
    assert!(
        !pressed.get() && !scene_shows_pressed_indication(&shell),
        "a disabled scroll modifier after an enabled one on the same node must not drop the press delay"
    );
    shell.update_at_frame_time_nanos(100_000_000 + TAP_INDICATION_DELAY_NANOS);
    assert!(
        pressed.get() && scene_shows_pressed_indication(&shell),
        "press must fire once TapIndicationDelay elapses on the mixed-scroll container"
    );
    shell.pointer_released();
}

#[test]
fn button_source_change_during_pending_delay_keeps_held_indication() {
    type ModeSlots = (
        cranpose_core::MutableState<u8>,
        MutableInteractionSource,
        MutableInteractionSource,
    );
    let slots: Rc<RefCell<Option<ModeSlots>>> = Rc::new(RefCell::new(None));
    let out = Rc::clone(&slots);

    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            let mode = cranpose_core::rememberMutableStateOf(|| 0u8);
            let source_a = rememberMutableInteractionSource();
            let source_b = rememberMutableInteractionSource();
            *out.borrow_mut() = Some((mode, source_a, source_b));
            Column(
                Modifier::empty()
                    .size(Size::new(300.0, 120.0))
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                move || {
                    let spec = match mode.get() {
                        0 => cranpose_ui::ButtonSpec::new().interaction_source(source_a),
                        1 => cranpose_ui::ButtonSpec::new().interaction_source(source_b),
                        _ => cranpose_ui::ButtonSpec::new(),
                    };
                    scrolled_white_button(spec);
                },
            );
        },
    );
    shell.set_viewport(320.0, 140.0);
    shell.set_buffer_size(320, 140);
    shell.update_at_frame_time_nanos(16_000_000);

    let (mode, source_a, source_b) = slots.borrow().unwrap();
    let pressed_a = source_a.collectIsPressedAsState();
    let pressed_b = source_b.collectIsPressedAsState();
    shell.set_pointer_source(PointerSource::Touch);

    touch_down_at(&mut shell, 100.0, 50.0, 100);
    shell.app_context().enter(|| mode.set(1));
    shell.update_at_frame_time_nanos(140_000_000);
    assert!(!pressed_a.get() && !pressed_b.get() && !scene_shows_pressed_indication(&shell));
    shell.update_at_frame_time_nanos(100_000_000 + TAP_INDICATION_DELAY_NANOS);
    assert!(!pressed_a.get());
    assert!(
        pressed_b.get() && scene_shows_pressed_indication(&shell),
        "swapping interaction_source during pending delay must keep the deadline for the new source and indication"
    );
    shell.pointer_released();
    shell.update_at_frame_time_nanos(240_000_000);

    touch_down_at(&mut shell, 100.0, 50.0, 300);
    shell.app_context().enter(|| mode.set(2));
    shell.update_at_frame_time_nanos(340_000_000);
    assert!(!scene_shows_pressed_indication(&shell));
    shell.update_at_frame_time_nanos(300_000_000 + TAP_INDICATION_DELAY_NANOS);
    assert!(
        !pressed_b.get() && scene_shows_pressed_indication(&shell),
        "removing interaction_source during pending delay must keep the held visual press indication"
    );
    shell.pointer_released();
}
