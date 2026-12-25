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
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
use cranpose::{
    AppLauncher, Box as ComposeBox, BoxSpec, Color, Modifier, WindowConfig, WindowModifierExt,
};
#[cfg(target_os = "linux")]
use cranpose_ui::{DragAndDropSource, DragAndDropTarget};
#[cfg(target_os = "linux")]
use x11_probe::{CloseOnDrop, POLL_STEP, TIMEOUT};
#[cfg(target_os = "linux")]
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConfigureWindowAux, ConnectionExt as _,
            MOTION_NOTIFY_EVENT, Window,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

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
    loop {
        let (x, y) = root_point(conn, root, primary_win, 0, 0)?;
        if i32::from(x) >= MOVED_X - 4 && i32::from(y) >= MOVED_Y - 4 {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "primary window did not reach ({MOVED_X}, {MOVED_Y}); stuck at ({x}, {y})"
            ));
        }
        x11_probe::pause(POLL_STEP);
    }
    x11_probe::pause(Duration::from_millis(160));
    Ok(())
}

#[cfg(target_os = "linux")]
fn drive_cross_window_drag(
    conn: &RustConnection,
    root: Window,
    existing: &[Window],
    dropped: &AtomicBool,
) -> Result<(), String> {
    let primary_win = x11_probe::find_mapped_window(conn, root, existing, PRIMARY_TITLE)?;
    let _close_guard = CloseOnDrop::new(conn, primary_win);
    let tool_win = x11_probe::find_mapped_window(conn, root, existing, TOOL_TITLE)?;
    x11_probe::pause(Duration::from_millis(160));

    // Move the primary window programmatically with zero pointer events on it.
    move_primary_without_pointer(conn, root, primary_win)?;

    let (tool_x, tool_y) = root_point(conn, root, tool_win, 80, 60)?;
    let (target_x, target_y) = root_point(conn, root, primary_win, 120, 100)?;

    fake_motion(conn, root, tool_x, tool_y)?;
    x11_probe::pause(Duration::from_millis(60));
    fake_button(conn, root, BUTTON_PRESS_EVENT)?;
    x11_probe::pause(Duration::from_millis(40));
    fake_motion(conn, root, tool_x + 24, tool_y)?;
    x11_probe::pause(Duration::from_millis(40));
    for step in 1..=5 {
        let x = tool_x + 24 + ((target_x - (tool_x + 24)) * step) / 5;
        let y = tool_y + ((target_y - tool_y) * step) / 5;
        fake_motion(conn, root, x, y)?;
        x11_probe::pause(POLL_STEP);
    }
    x11_probe::pause(Duration::from_millis(80));
    fake_button(conn, root, BUTTON_RELEASE_EVENT)?;

    let deadline = Instant::now() + Duration::from_secs(2);
    while !dropped.load(Ordering::Acquire) {
        if Instant::now() >= deadline {
            return Err(format!(
                "drop from tool window ({tool_x}, {tool_y}) onto moved primary ({target_x}, {target_y}) was not received"
            ));
        }
        x11_probe::pause(POLL_STEP);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_cross_window_drag_test() {
    let (conn, root, existing) = x11_probe::connect_display();
    let dropped = Arc::new(AtomicBool::new(false));
    let probe_dropped = Arc::clone(&dropped);
    let (tx, rx) = mpsc::channel();
    let probe = thread::spawn(move || {
        drop(tx.send(drive_cross_window_drag(
            &conn,
            root,
            &existing,
            &probe_dropped,
        )));
    });

    AppLauncher::new()
        .with_title(PRIMARY_TITLE)
        .with_size(PRIMARY_W, PRIMARY_H)
        .with_developer_inspector(false)
        .try_run(move || {
            let on_drop_flag = Arc::clone(&dropped);
            let target = DragAndDropTarget::new().on_drop(move |payload, _| {
                if payload.downcast_ref::<u64>().copied() == Some(PAYLOAD) {
                    on_drop_flag.store(true, Ordering::Release);
                    true
                } else {
                    false
                }
            });
            ComposeBox(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.15, 0.25, 0.35, 1.0))
                    .drag_and_drop_target(target),
                BoxSpec::default(),
                || {
                    let tool_config = WindowConfig::borderless(TOOL_TITLE, TOOL_W, TOOL_H)
                        .with_position(40.0, 320.0);
                    ComposeBox(
                        Modifier::empty()
                            .window(tool_config)
                            .size_points(TOOL_W, TOOL_H),
                        BoxSpec::default(),
                        || {
                            ComposeBox(
                                Modifier::empty()
                                    .fill_max_size()
                                    .background(Color(0.35, 0.2, 0.15, 1.0))
                                    .drag_and_drop_source(DragAndDropSource::new(PAYLOAD)),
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
