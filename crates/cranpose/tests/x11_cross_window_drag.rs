// Moving the primary window without sending it a pointer event must still
// update its screen origin immediately so a cross-window drag starting in a
// second window drops onto a target in the moved primary window.

#![forbid(unsafe_code)]

#[path = "support/display_test.rs"]
mod display_test;
#[cfg(target_os = "linux")]
#[path = "support/x11_probe.rs"]
mod x11_probe;

#[cfg(target_os = "linux")]
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
use cranpose::{
    AppLauncher, Box as ComposeBox, BoxSpec, Color, Modifier, WindowConfig, WindowModifierExt,
    after_first_present,
};
#[cfg(target_os = "linux")]
use cranpose_ui::{DragAndDropOutcome, DragAndDropSource, DragAndDropTarget};
#[cfg(target_os = "linux")]
use x11_probe::{CloseOnDrop, POLL_STEP, TIMEOUT};
#[cfg(target_os = "linux")]
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, CONFIGURE_NOTIFY_EVENT, ConfigureNotifyEvent,
            ConfigureWindowAux, ConnectionExt as _, EventMask, MOTION_NOTIFY_EVENT, Window,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

#[cfg(target_os = "linux")]
#[derive(Default)]
struct DragTrace {
    primary_presented: AtomicBool,
    started: AtomicBool,
    entered: AtomicBool,
    dropped: AtomicBool,
    ended: Mutex<Option<DragAndDropOutcome>>,
}

#[cfg(target_os = "linux")]
const PRIMARY_TITLE: &str = "x11-cross-drag-primary";
#[cfg(target_os = "linux")]
const TOOL_TITLE: &str = "x11-cross-drag-tool";
#[cfg(target_os = "linux")]
const PRIMARY_W: u32 = 240;
#[cfg(target_os = "linux")]
const PRIMARY_H: u32 = 200;
#[cfg(target_os = "linux")]
const TOOL_W: f32 = 160.0;
#[cfg(target_os = "linux")]
const TOOL_H: f32 = 120.0;
#[cfg(target_os = "linux")]
const MOVED_X: i32 = 360;
#[cfg(target_os = "linux")]
const MOVED_Y: i32 = 280;
#[cfg(target_os = "linux")]
const PAYLOAD: u64 = 42;

fn main() {
    display_test::run(
        "x11_cross_window_drag_lands_after_primary_moves_without_pointer",
        || {
            #[cfg(target_os = "linux")]
            run_cross_window_drag_test();
        },
    );
}

#[cfg(target_os = "linux")]
fn root_point(
    conn: &RustConnection,
    root: Window,
    window: Window,
    x: i16,
    y: i16,
) -> Result<(i16, i16), String> {
    let reply = conn
        .translate_coordinates(window, root, x, y)
        .map_err(|e| format!("translate_coordinates: {e}"))?
        .reply()
        .map_err(|e| format!("translate_coordinates reply: {e}"))?;
    Ok((reply.dst_x, reply.dst_y))
}

#[cfg(target_os = "linux")]
fn fake_motion(conn: &RustConnection, root: Window, x: i16, y: i16) -> Result<(), String> {
    conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, x11rb::CURRENT_TIME, root, x, y, 0)
        .map_err(|e| format!("xtest motion: {e}"))?;
    conn.flush().map_err(|e| format!("x11 flush: {e}"))
}

#[cfg(target_os = "linux")]
fn fake_button(conn: &RustConnection, root: Window, event_type: u8) -> Result<(), String> {
    conn.xtest_fake_input(event_type, 1, x11rb::CURRENT_TIME, root, 0, 0, 0)
        .map_err(|e| format!("xtest button: {e}"))?;
    conn.flush().map_err(|e| format!("x11 flush: {e}"))
}

#[cfg(target_os = "linux")]
fn move_primary_without_pointer(
    conn: &RustConnection,
    root: Window,
    primary_win: Window,
) -> Result<(), String> {
    conn.configure_window(
        primary_win,
        &ConfigureWindowAux::new().x(MOVED_X).y(MOVED_Y),
    )
    .map_err(|e| format!("configure_window: {e}"))?;
    conn.flush().map_err(|e| format!("flush move: {e}"))?;
    let deadline = Instant::now() + TIMEOUT;
    let (x, y) = loop {
        let (x, y) = root_point(conn, root, primary_win, 0, 0)?;
        if i32::from(x) >= MOVED_X - 4 && i32::from(y) >= MOVED_Y - 4 {
            break (x, y);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "primary window did not reach ({MOVED_X}, {MOVED_Y}); stuck at ({x}, {y})"
            ));
        }
        x11_probe::pause(POLL_STEP);
    };
    let geom = conn
        .get_geometry(primary_win)
        .map_err(|e| format!("get_geometry: {e}"))?
        .reply()
        .map_err(|e| format!("get_geometry reply: {e}"))?;
    // ICCCM 4.1.5: winit-x11 emits WindowEvent::Moved on synthetic root-relative
    // ConfigureNotify events sent by the WM; under unmanaged Xvfb send it here.
    let notify = ConfigureNotifyEvent {
        response_type: CONFIGURE_NOTIFY_EVENT,
        sequence: 0,
        event: primary_win,
        window: primary_win,
        above_sibling: x11rb::NONE,
        x,
        y,
        width: geom.width,
        height: geom.height,
        border_width: geom.border_width,
        override_redirect: false,
    };
    conn.send_event(false, primary_win, EventMask::STRUCTURE_NOTIFY, notify)
        .map_err(|e| format!("send synthetic ConfigureNotify: {e}"))?;
    conn.flush()
        .map_err(|e| format!("flush synthetic ConfigureNotify: {e}"))?;
    x11_probe::pause(Duration::from_millis(120));
    Ok(())
}

#[cfg(target_os = "linux")]
fn wait_for_flag(flag: &AtomicBool, label: &str) -> Result<(), String> {
    let deadline = Instant::now() + TIMEOUT;
    while !flag.load(Ordering::Acquire) {
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for {label}"));
        }
        x11_probe::pause(POLL_STEP);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn start_drag_in_tool(
    conn: &RustConnection,
    root: Window,
    tool_x: i16,
    tool_y: i16,
    trace: &DragTrace,
) -> Result<(), String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        fake_motion(conn, root, tool_x, tool_y)?;
        x11_probe::pause(Duration::from_millis(40));
        fake_button(conn, root, BUTTON_PRESS_EVENT)?;
        x11_probe::pause(Duration::from_millis(40));
        fake_motion(conn, root, tool_x + 24, tool_y)?;
        let settle = Instant::now() + Duration::from_millis(200);
        while Instant::now() < settle {
            if trace.started.load(Ordering::Acquire) {
                return Ok(());
            }
            x11_probe::pause(POLL_STEP);
        }
        fake_button(conn, root, BUTTON_RELEASE_EVENT)?;
        if Instant::now() >= deadline {
            return Err(format!(
                "drag did not start from tool window at ({tool_x}, {tool_y})"
            ));
        }
        x11_probe::pause(Duration::from_millis(80));
    }
}

#[cfg(target_os = "linux")]
fn drive_cross_window_drag(
    conn: &RustConnection,
    root: Window,
    existing: &[Window],
    trace: &DragTrace,
) -> Result<(), String> {
    let primary_win = x11_probe::find_mapped_window(conn, root, existing, PRIMARY_TITLE)?;
    let _close_guard = CloseOnDrop::new(conn, primary_win);
    let tool_win = x11_probe::find_mapped_window(conn, root, existing, TOOL_TITLE)?;
    wait_for_flag(&trace.primary_presented, "primary Frame 0 present")?;
    x11_probe::pause(Duration::from_millis(80));

    // Move the primary window programmatically with zero pointer events on it.
    move_primary_without_pointer(conn, root, primary_win)?;

    let (tool_x, tool_y) = root_point(conn, root, tool_win, 80, 60)?;
    let (target_x, target_y) = root_point(conn, root, primary_win, 120, 100)?;

    start_drag_in_tool(conn, root, tool_x, tool_y, trace)?;
    for step in 1..=5 {
        let x = tool_x + 24 + ((target_x - (tool_x + 24)) * step) / 5;
        let y = tool_y + ((target_y - tool_y) * step) / 5;
        fake_motion(conn, root, x, y)?;
        x11_probe::pause(POLL_STEP);
    }
    x11_probe::pause(Duration::from_millis(80));
    fake_button(conn, root, BUTTON_RELEASE_EVENT)?;

    let deadline = Instant::now() + Duration::from_secs(2);
    while !trace.dropped.load(Ordering::Acquire) {
        let ended = trace.ended.lock().ok().and_then(|slot| *slot);
        if (ended.is_some() || Instant::now() >= deadline) && !trace.dropped.load(Ordering::Acquire)
        {
            return Err(format!(
                "drop from tool window ({tool_x}, {tool_y}) onto moved primary ({target_x}, {target_y}) was not received (started={}, entered={}, ended={ended:?})",
                trace.started.load(Ordering::Acquire),
                trace.entered.load(Ordering::Acquire),
            ));
        }
        x11_probe::pause(POLL_STEP);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_cross_window_drag_test() {
    let (conn, root, existing) = x11_probe::connect_display();
    let trace = Arc::new(DragTrace::default());
    let first_present_trace = Arc::clone(&trace);
    after_first_present(move || {
        first_present_trace
            .primary_presented
            .store(true, Ordering::Release);
    });
    let probe_trace = Arc::clone(&trace);
    let (tx, rx) = mpsc::channel();
    let probe = thread::spawn(move || {
        drop(tx.send(drive_cross_window_drag(
            &conn,
            root,
            &existing,
            &probe_trace,
        )));
    });

    AppLauncher::new()
        .with_title(PRIMARY_TITLE)
        .with_size(PRIMARY_W, PRIMARY_H)
        .with_developer_inspector(false)
        .try_run(move || {
            let enter_trace = Arc::clone(&trace);
            let drop_trace = Arc::clone(&trace);
            let start_trace = Arc::clone(&trace);
            let end_trace = Arc::clone(&trace);
            let target = DragAndDropTarget::new()
                .on_entered(move |_| {
                    enter_trace.entered.store(true, Ordering::Release);
                })
                .on_drop(move |payload, _| {
                    if payload.downcast_ref::<u64>().copied() == Some(PAYLOAD) {
                        drop_trace.dropped.store(true, Ordering::Release);
                        true
                    } else {
                        false
                    }
                });
            let source = DragAndDropSource::new(PAYLOAD)
                .on_started(move |_| {
                    start_trace.started.store(true, Ordering::Release);
                })
                .on_ended(move |outcome| {
                    if let Ok(mut slot) = end_trace.ended.lock() {
                        *slot = Some(outcome);
                    }
                });
            ComposeBox(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.15, 0.25, 0.35, 1.0))
                    .drag_and_drop_target(target),
                BoxSpec::default(),
                move || {
                    let tool_config = WindowConfig::borderless(TOOL_TITLE, TOOL_W, TOOL_H)
                        .with_position(40.0, 320.0);
                    let source = source.clone();
                    ComposeBox(
                        Modifier::empty()
                            .window(tool_config)
                            .size_points(TOOL_W, TOOL_H),
                        BoxSpec::default(),
                        move || {
                            ComposeBox(
                                Modifier::empty()
                                    .fill_max_size()
                                    .background(Color(0.35, 0.2, 0.15, 1.0))
                                    .drag_and_drop_source(source.clone()),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                },
            );
        })
        .expect("AppLauncher::try_run succeeds on X11");

    probe.join().expect("probe thread finished");
    if let Err(message) = rx.recv().expect("probe result") {
        panic!("{message}");
    }
}
