#![forbid(unsafe_code)]

const TEST_NAME: &str = "a_custom_cursor_shows_again_through_app_launcher";

#[expect(
    clippy::print_stdout,
    reason = "cargo test and nextest read libtest list and result lines"
)]
fn main() {
    let mut list = false;
    let mut ignored = false;
    let mut include_ignored = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--bench" => return,
            "--list" => list = true,
            "--ignored" => ignored = true,
            "--include-ignored" => include_ignored = true,
            _ => {}
        }
    }
    if list {
        if ignored || include_ignored {
            println!("{TEST_NAME}: test");
        }
        return;
    }
    if !ignored && !include_ignored {
        return;
    }
    #[cfg(target_os = "linux")]
    linux::run();
    println!("test {TEST_NAME} ... ok");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use cranpose::{
        AppLauncher, Box as ComposeBox, BoxSpec, ImageBitmap, Modifier, PointerIcon, Row, RowSpec,
        Size,
    };
    use x11rb::{
        connection::Connection,
        protocol::{
            xfixes::ConnectionExt as _,
            xproto::{
                AtomEnum, CLIENT_MESSAGE_EVENT, ClientMessageData, ClientMessageEvent,
                ConnectionExt as _, EventMask, MOTION_NOTIFY_EVENT, MapState, Window,
            },
            xtest::ConnectionExt as _,
        },
        rust_connection::RustConnection,
    };

    const RED: u32 = 0xffff_0000;
    const BLUE: u32 = 0xff00_00ff;
    const WINDOW_TITLE: &str = "x11-cursor-regression";
    const WINDOW_WIDTH: u32 = 128;
    const WINDOW_HEIGHT: u32 = 64;
    const STRIP_WIDTH: f32 = 64.0;
    const POLL_STEP: Duration = Duration::from_millis(20);
    const TIMEOUT: Duration = Duration::from_secs(10);

    fn pause() {
        #[expect(
            clippy::disallowed_methods,
            reason = "waits for X server window mapping and cursor replies"
        )]
        thread::sleep(POLL_STEP);
    }

    fn solid_icon(argb: u32) -> PointerIcon {
        let [_, r, g, b] = argb.to_be_bytes();
        let rgba = [r, g, b, 0xff];
        let image = ImageBitmap::from_rgba8(8, 8, rgba.repeat(64)).expect("cursor image");
        PointerIcon::custom(image, 0, 0).expect("custom cursor")
    }

    fn has_title(conn: &RustConnection, window: Window, title: &[u8]) -> bool {
        conn.get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 64)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.value == title)
    }

    fn find_mapped_window(
        conn: &RustConnection,
        root: Window,
        existing: &[Window],
    ) -> Result<Window, String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let tree = conn
                .query_tree(root)
                .map_err(|e| format!("query_tree: {e}"))?
                .reply()
                .map_err(|e| format!("query_tree reply: {e}"))?;
            for child in tree.children {
                if existing.contains(&child) {
                    continue;
                }
                let Ok(attr_cookie) = conn.get_window_attributes(child) else {
                    continue;
                };
                if let Ok(attr) = attr_cookie.reply()
                    && attr.map_state == MapState::VIEWABLE
                    && has_title(conn, child, WINDOW_TITLE.as_bytes())
                {
                    return Ok(child);
                }
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for X11 window".to_string());
            }
            pause();
        }
    }

    fn wait_for_cursor(
        conn: &RustConnection,
        root: Window,
        window: Window,
        x: i16,
        y: i16,
        wanted: u32,
    ) -> Option<u32> {
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut jitter = 0i16;
        loop {
            if let Ok(cookie) = conn.translate_coordinates(window, root, x + jitter, y)
                && let Ok(coords) = cookie.reply()
            {
                drop(conn.xtest_fake_input(
                    MOTION_NOTIFY_EVENT,
                    0,
                    x11rb::CURRENT_TIME,
                    root,
                    coords.dst_x,
                    coords.dst_y,
                    0,
                ));
                drop(conn.flush());
            }
            jitter = if jitter == 0 { 1 } else { 0 };
            let shown = conn
                .xfixes_get_cursor_image()
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|r| r.cursor_image.first().copied());
            if shown == Some(wanted) || Instant::now() >= deadline {
                return shown;
            }
            pause();
        }
    }

    fn request_close(conn: &RustConnection, window: Window) {
        let wm_protocols = conn
            .intern_atom(false, b"WM_PROTOCOLS")
            .expect("intern WM_PROTOCOLS")
            .reply()
            .expect("WM_PROTOCOLS reply")
            .atom;
        let wm_delete = conn
            .intern_atom(false, b"WM_DELETE_WINDOW")
            .expect("intern WM_DELETE_WINDOW")
            .reply()
            .expect("WM_DELETE_WINDOW reply")
            .atom;
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window,
            type_: wm_protocols,
            data: ClientMessageData::from([wm_delete, 0, 0, 0, 0]),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            drop(conn.send_event(false, window, EventMask::NO_EVENT, event));
            drop(conn.flush());
            let still_open = conn
                .get_window_attributes(window)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some();
            if !still_open || Instant::now() >= deadline {
                break;
            }
            pause();
        }
    }

    struct CloseOnDrop<'a> {
        conn: &'a RustConnection,
        window: Window,
    }

    impl Drop for CloseOnDrop<'_> {
        fn drop(&mut self) {
            request_close(self.conn, self.window);
        }
    }

    fn probe_cursor_cycle(
        existing: &[Window],
        root: Window,
        conn: &RustConnection,
    ) -> Result<(), String> {
        conn.xfixes_query_version(5, 0)
            .map_err(|e| format!("xfixes query: {e}"))?
            .reply()
            .map_err(|e| format!("xfixes reply: {e}"))?;
        let window = find_mapped_window(conn, root, existing)?;
        let _close_guard = CloseOnDrop { conn, window };
        let geom = conn
            .get_geometry(window)
            .map_err(|e| format!("get_geometry: {e}"))?
            .reply()
            .map_err(|e| format!("get_geometry reply: {e}"))?;
        let left_x = i16::try_from((geom.width / 4).max(1)).expect("left_x fits i16");
        let right_x = i16::try_from(((geom.width * 3) / 4).max(1)).expect("right_x fits i16");
        let mid_y = i16::try_from((geom.height / 2).max(1)).expect("mid_y fits i16");
        let first_red = wait_for_cursor(conn, root, window, left_x, mid_y, RED);
        let middle_blue = wait_for_cursor(conn, root, window, right_x, mid_y, BLUE);
        let second_red = wait_for_cursor(conn, root, window, left_x, mid_y, RED);
        drop(_close_guard);
        if first_red != Some(RED) {
            return Err(format!(
                "expected initial RED ({RED:#x}), got {first_red:#x?} (blue={middle_blue:#x?}, red2={second_red:#x?})"
            ));
        }
        if middle_blue != Some(BLUE) {
            return Err(format!("expected BLUE ({BLUE:#x}), got {middle_blue:#x?}"));
        }
        if second_red != Some(RED) {
            return Err(format!(
                "expected RED ({RED:#x}) again, got {second_red:#x?}"
            ));
        }
        Ok(())
    }

    pub(super) fn run() {
        let (conn, screen_num) = x11rb::connect(None).expect("connect to X11 display");
        let root = conn.setup().roots[screen_num].root;
        let existing: Vec<Window> = conn
            .query_tree(root)
            .expect("initial query_tree")
            .reply()
            .expect("initial tree")
            .children;

        let (tx, rx) = mpsc::channel();
        let probe = thread::spawn(move || {
            drop(tx.send(probe_cursor_cycle(&existing, root, &conn)));
        });

        let red = solid_icon(RED);
        let blue = solid_icon(BLUE);
        AppLauncher::new()
            .with_title(WINDOW_TITLE)
            .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
            .with_developer_inspector(false)
            .try_run(move || {
                let red = red.clone();
                let blue = blue.clone();
                Row(
                    Modifier::empty().fill_max_size(),
                    RowSpec::default(),
                    move || {
                        ComposeBox(
                            Modifier::empty()
                                .size(Size::new(STRIP_WIDTH, WINDOW_HEIGHT as f32))
                                .pointer_icon(red.clone()),
                            BoxSpec::default(),
                            || {},
                        );
                        ComposeBox(
                            Modifier::empty()
                                .size(Size::new(STRIP_WIDTH, WINDOW_HEIGHT as f32))
                                .pointer_icon(blue.clone()),
                            BoxSpec::default(),
                            || {},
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
}
