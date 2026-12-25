#![cfg(target_os = "linux")]

use std::{
    thread,
    time::{Duration, Instant},
};

use x11rb::{
    connection::Connection,
    protocol::xproto::{
        AtomEnum, CLIENT_MESSAGE_EVENT, ClientMessageData, ClientMessageEvent, ConnectionExt as _,
        EventMask, MapState, Window,
    },
    rust_connection::RustConnection,
};

pub(crate) const POLL_STEP: Duration = Duration::from_millis(20);
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) fn pause(duration: Duration) {
    #[expect(
        clippy::disallowed_methods,
        reason = "waits for X server window mapping, moves, and pointer replies"
    )]
    thread::sleep(duration);
}

pub(crate) fn connect_display() -> (RustConnection, Window, Vec<Window>) {
    let (conn, screen_num) = x11rb::connect(None).expect("connect to X11 display");
    let root = conn.setup().roots[screen_num].root;
    let existing = conn
        .query_tree(root)
        .expect("initial query_tree")
        .reply()
        .expect("initial tree")
        .children;
    (conn, root, existing)
}

fn has_title(conn: &RustConnection, window: Window, title: &[u8]) -> bool {
    conn.get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 64)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|reply| reply.value == title)
}

pub(crate) fn find_mapped_window(
    conn: &RustConnection,
    root: Window,
    existing: &[Window],
    title: &str,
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
                && has_title(conn, child, title.as_bytes())
            {
                return Ok(child);
            }
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for X11 window {title:?}"));
        }
        pause(POLL_STEP);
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
        pause(POLL_STEP);
    }
}

pub(crate) struct CloseOnDrop<'a> {
    conn: &'a RustConnection,
    window: Window,
}

impl<'a> CloseOnDrop<'a> {
    pub(crate) fn new(conn: &'a RustConnection, window: Window) -> Self {
        Self { conn, window }
    }
}

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        request_close(self.conn, self.window);
    }
}
