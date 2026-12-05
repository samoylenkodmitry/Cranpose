//! The X11 connection through which native windows do what winit leaves
//! out: read the pointer anywhere on the screen and the windows' positions,
//! and keep an overlay off the task bar.

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
use std::{cell::RefCell, sync::Arc};

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
use winit::{dpi::PhysicalPosition, window::Window};

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
use super::event_loop::NativeWindowPointerState;

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
pub(super) struct X11WindowClient {
    connection: x11rb::rust_connection::RustConnection,
    root: u32,
}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
enum X11WindowClientState {
    Available(Box<X11WindowClient>),
    Unavailable,
}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
#[derive(Default)]
pub(super) struct NativeWindowPlatformProbe {
    x11_window_client: RefCell<Option<X11WindowClientState>>,
}

#[cfg(not(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
)))]
#[derive(Default)]
pub(super) struct NativeWindowPlatformProbe {}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
impl NativeWindowPlatformProbe {
    pub(super) fn probe_x11_window_client<R>(
        &self,
        f: impl FnOnce(&X11WindowClient) -> R,
    ) -> Option<R> {
        if self.x11_window_client.borrow().is_none() {
            *self.x11_window_client.borrow_mut() =
                Some(X11WindowClient::connect().map(Box::new).map_or(
                    X11WindowClientState::Unavailable,
                    X11WindowClientState::Available,
                ));
        }

        match self.x11_window_client.borrow().as_ref()? {
            X11WindowClientState::Available(client) => Some(f(client)),
            X11WindowClientState::Unavailable => None,
        }
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
impl X11WindowClient {
    fn connect() -> Option<Self> {
        use x11rb::connection::Connection;

        let (connection, screen_num) = x11rb::connect(None).ok()?;
        let root = connection.setup().roots.get(screen_num)?.root;
        Some(Self { connection, root })
    }

    pub(super) fn pointer_state(&self) -> Option<NativeWindowPointerState> {
        use x11rb::protocol::xproto::{ConnectionExt, KeyButMask};

        let reply = self
            .connection
            .query_pointer(self.root)
            .ok()?
            .reply()
            .ok()?;
        let mask = u16::from(reply.mask);
        Some(NativeWindowPointerState {
            position: PhysicalPosition::new(reply.root_x as f64, reply.root_y as f64),
            primary_down: mask & u16::from(KeyButMask::BUTTON1) != 0,
        })
    }

    pub(super) fn configure_windows(&self, windows: &[(u32, PhysicalPosition<i32>)]) -> Option<()> {
        use x11rb::{
            connection::Connection,
            protocol::xproto::{ConfigureWindowAux, ConnectionExt},
        };

        for (window, position) in windows {
            self.connection
                .configure_window(
                    *window,
                    &ConfigureWindowAux::new().x(position.x).y(position.y),
                )
                .ok()?;
        }
        self.connection.flush().ok()?;
        Some(())
    }

    // Keeps an overlay `window` off the task bar and the pager and on every
    // desktop, through the EWMH state requests to the root window; any other
    // level takes those states away. A window the window manager has not
    // mapped yet reads the states from its property instead.
    pub(super) fn set_overlay_state(&self, window: u32, level: crate::WindowLevel) -> Option<()> {
        let overlay = level == crate::WindowLevel::Overlay;
        use x11rb::{
            connection::Connection,
            protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, PropMode},
            wrapper::ConnectionExt as _,
        };

        let atom = |name: &[u8]| {
            self.connection
                .intern_atom(false, name)
                .ok()?
                .reply()
                .ok()
                .map(|reply| reply.atom)
        };
        let state = atom(b"_NET_WM_STATE")?;
        let states = [
            atom(b"_NET_WM_STATE_SKIP_TASKBAR")?,
            atom(b"_NET_WM_STATE_SKIP_PAGER")?,
            atom(b"_NET_WM_STATE_STICKY")?,
        ];
        if overlay {
            self.connection
                .change_property32(PropMode::APPEND, window, state, AtomEnum::ATOM, &states)
                .ok()?;
        }
        // EWMH asks one or two states per request: 1 adds and 0 removes, and
        // the last 1 names an application as the source.
        let action = u32::from(overlay);
        for pair in [[states[0], states[1]], [states[2], 0]] {
            let request =
                ClientMessageEvent::new(32, window, state, [action, pair[0], pair[1], 1, 0]);
            self.connection
                .send_event(
                    false,
                    self.root,
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    request,
                )
                .ok()?;
        }
        self.connection.flush().ok()?;
        Some(())
    }

    pub(super) fn window_surface_position(&self, window: u32) -> Option<PhysicalPosition<i32>> {
        use x11rb::protocol::xproto::ConnectionExt;

        let reply = self
            .connection
            .translate_coordinates(window, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        Some(PhysicalPosition::new(
            reply.dst_x as i32,
            reply.dst_y as i32,
        ))
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
pub(super) fn native_window_x11_id(window: &Arc<dyn Window>) -> Option<u32> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => Some(handle.window as u32),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}
