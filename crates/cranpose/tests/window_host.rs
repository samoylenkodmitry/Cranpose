use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose::{
    WindowConfig, WindowModifierExt, WindowResizeDirection, prelude::*, window_host::WindowHost,
};
use cranpose_app_shell::{AppShell, PointerSource, RootId, WheelScroll, default_root_key};
use cranpose_render_pixels::PixelsRenderer;

type EventLog = Rc<RefCell<Vec<&'static str>>>;

fn track_hover(
    modifier: Modifier,
    events: &EventLog,
    enter: &'static str,
    exit: &'static str,
) -> Modifier {
    let log = Rc::clone(events);
    modifier.pointer_input((), move |scope| {
        let log = Rc::clone(&log);
        async move {
            scope
                .await_pointer_event_scope(|await_scope| async move {
                    loop {
                        match await_scope.await_pointer_event().await.kind {
                            PointerEventKind::Enter => log.borrow_mut().push(enter),
                            PointerEventKind::Exit => log.borrow_mut().push(exit),
                            _ => {}
                        }
                    }
                })
                .await;
        }
    })
}

fn compose_tool_window(events: &EventLog, scroll_out: &Rc<Cell<Option<ScrollState>>>) {
    let ev_w = Rc::clone(events);
    let sc_out = Rc::clone(scroll_out);
    let cfg = WindowConfig::new("Tool", 200.0, 160.0);
    Column(
        Modifier::empty().window(cfg).size_points(200.0, 160.0),
        ColumnSpec::default(),
        move || {
            let ev_start = Rc::clone(&ev_w);
            let ev_end = Rc::clone(&ev_w);
            let title_mod = track_hover(
                Modifier::empty()
                    .fill_max_width()
                    .height(32.0)
                    .window_drag_area(
                        move || ev_start.borrow_mut().push("drag:start"),
                        move || ev_end.borrow_mut().push("drag:end"),
                    ),
                &ev_w,
                "win:enter",
                "win:exit",
            );
            Box(title_mod, BoxSpec::default(), || {});
            let scroll = rememberScrollState!(0.0);
            sc_out.set(Some(scroll));
            Column(
                Modifier::empty()
                    .fill_max_width()
                    .height(100.0)
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                || {
                    Box(
                        Modifier::empty().fill_max_width().height(400.0),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            Box(
                Modifier::empty()
                    .fill_max_width()
                    .height(28.0)
                    .window_resize_area(WindowResizeDirection::SouthEast),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn click_window(
    host: &WindowHost,
    shell: &mut AppShell<PixelsRenderer>,
    root: RootId,
    pos: (f32, f32),
    drags: &Rc<Cell<u32>>,
    resize: &Rc<Cell<Option<WindowResizeDirection>>>,
) {
    let drags = Rc::clone(drags);
    let resize = Rc::clone(resize);
    host.with_interaction(
        move || {
            drags.set(drags.get() + 1);
            true
        },
        move |dir| resize.set(Some(dir)),
        || {
            let mut surf = shell.surface(root).expect("window surface");
            surf.set_cursor(pos.0, pos.1);
            surf.mouse_button_pressed(PointerButton::Primary);
            surf.mouse_button_released(PointerButton::Primary);
        },
    );
}

#[test]
fn pixels_window_host_routes_window_drag_resize_hover_and_wheel() {
    let host = WindowHost::new();
    let events = Rc::new(RefCell::new(Vec::new()));
    let drags = Rc::new(Cell::new(0u32));
    let resize_dir = Rc::new(Cell::new(None));
    let scroll_holder = Rc::new(Cell::new(None));

    let ev_root = Rc::clone(&events);
    let scroll_out = Rc::clone(&scroll_holder);
    let mut shell = host.in_scope(|| {
        AppShell::new_with_size_and_density(
            PixelsRenderer::new(),
            default_root_key(),
            move || {
                let bg = track_hover(
                    Modifier::empty().fill_max_size(),
                    &ev_root,
                    "primary:enter",
                    "primary:exit",
                );
                Box(bg, BoxSpec::default(), || {});
                compose_tool_window(&ev_root, &scroll_out);
            },
            (640, 480),
            (640.0, 480.0),
            1.0,
        )
    });

    assert!(host.has_windows());
    let windows = host.windows();
    assert_eq!(windows.len(), 1);
    let win = &windows[0];
    assert_eq!(win.title(), "Tool");
    assert!(host.contains(win.id()));

    win.set_layout_size(Size::new(200.0, 160.0));
    shell.add_window_surface(win.id(), PixelsRenderer::new(), (200, 160), (200.0, 160.0));
    host.in_scope(|| {
        let _ = shell.update_at_frame_time_nanos(16_000_000);
    });

    shell.primary().set_pointer_source(PointerSource::Mouse);
    shell.primary().set_cursor(10.0, 10.0);
    shell.primary().set_cursor(-1.0, -1.0);

    let root = RootId::Window(win.id());
    shell
        .surface(root)
        .expect("window surface")
        .set_pointer_source(PointerSource::Mouse);
    click_window(&host, &mut shell, root, (20.0, 16.0), &drags, &resize_dir);
    assert_eq!(drags.get(), 1);

    click_window(&host, &mut shell, root, (20.0, 146.0), &drags, &resize_dir);
    assert_eq!(resize_dir.get(), Some(WindowResizeDirection::SouthEast));

    let scrolled = shell
        .surface(root)
        .expect("window surface")
        .wheel_scrolled_at(50.0, 80.0, WheelScroll::new(Point::new(0.0, -40.0), 32));
    assert!(scrolled);
    assert!(
        scroll_holder
            .get()
            .expect("scroll state")
            .value_non_reactive()
            > 0.0
    );

    let recorded = events.borrow();
    for expected in [
        "primary:enter",
        "primary:exit",
        "win:enter",
        "win:exit",
        "drag:start",
        "drag:end",
    ] {
        assert!(
            recorded.contains(&expected),
            "missing {expected} in {recorded:?}"
        );
    }
}
