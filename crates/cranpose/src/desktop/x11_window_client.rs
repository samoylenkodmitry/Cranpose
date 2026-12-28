//! The X11 connection through which native windows do what winit leaves
//! out: read the pointer anywhere on the screen and the windows' positions,
//! declare a window's level and focus before it is mapped, and keep an
//! overlay off the task bar.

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
use super::{event_loop::NativeWindowPointerState, native_window_show::FocusOnShow};

// What an overlay asks of the window manager on top of its place above the
// other windows.
#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
const OVERLAY_STATES: [&[u8]; 3] = [
    b"_NET_WM_STATE_SKIP_TASKBAR",
    b"_NET_WM_STATE_SKIP_PAGER",
    b"_NET_WM_STATE_STICKY",
];

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
pub(super) struct X11WindowClient {
    connection: x11rb::rust_connection::RustConnection,
    root: u32,
    screen: usize,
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

#[cfg(not(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
)))]
impl NativeWindowPlatformProbe {
    pub(super) fn answers_after_a_wait(&self) -> bool {
        false
    }
}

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

    // Whether a question about the pointer waits for an X server.
    pub(super) fn answers_after_a_wait(&self) -> bool {
        self.probe_x11_window_client(|_| ()).is_some()
    }

    // Whether the window system keeps no copy of what another window covers
    // of `window`: an X server does so without a compositor.
    pub(super) fn loses_what_is_covered(&self, window: &Arc<dyn Window>) -> bool {
        native_window_x11_id(window).is_some()
            && self
                .probe_x11_window_client(X11WindowClient::has_compositor)
                .flatten()
                == Some(false)
    }

    // Lets `ask` tell the X server something about `window`. A Wayland window
    // has no X11 id and no say over its stacking and its focus.
    pub(super) fn ask_for_window(
        &self,
        window: &Arc<dyn Window>,
        what: &str,
        ask: impl FnOnce(&X11WindowClient, u32) -> Option<()>,
    ) {
        let Some(id) = native_window_x11_id(window) else {
            return;
        };
        if self
            .probe_x11_window_client(|client| ask(client, id))
            .flatten()
            .is_none()
        {
            log::warn!("cranpose: the X server did not take the {what} of a window");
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

        let (connection, screen) = x11rb::connect(None).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        Some(Self {
            connection,
            root,
            screen,
        })
    }

    // A compositor owns the selection `_NET_WM_CM_S` of its screen.
    fn has_compositor(&self) -> Option<bool> {
        use x11rb::protocol::xproto::ConnectionExt;

        let selection = self.atom(format!("_NET_WM_CM_S{}", self.screen).as_bytes())?;
        let owner = self.connection.get_selection_owner(selection).ok()?;
        Some(owner.reply().ok()?.owner != x11rb::NONE)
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

    // Writes what the window manager reads as it maps `window`: the states of
    // its level, and a user time of 0 when the window must not take the
    // focus. A level that the mapped window asks for comes too late: xfwm4
    // then puts the window below the one that it raised last.
    pub(super) fn declare_before_map(
        &self,
        window: u32,
        level: crate::WindowLevel,
        focus: FocusOnShow,
    ) -> Option<()> {
        use x11rb::{
            protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
            wrapper::ConnectionExt as _,
        };

        let mut states = Vec::with_capacity(1 + OVERLAY_STATES.len());
        if level != crate::WindowLevel::Normal {
            states.push(self.atom(b"_NET_WM_STATE_ABOVE")?);
        }
        if level == crate::WindowLevel::Overlay {
            states.extend(self.overlay_states()?);
        }
        let connection = &self.connection;
        connection
            .change_property32(
                PropMode::REPLACE,
                window,
                self.atom(b"_NET_WM_STATE")?,
                AtomEnum::ATOM,
                &states,
            )
            .ok()?;
        let user_time = self.atom(b"_NET_WM_USER_TIME")?;
        // winit maps the window through a connection of its own, so the
        // server has to hold both properties first.
        if focus == FocusOnShow::Take {
            connection.delete_property(window, user_time).ok()?
        } else {
            connection
                .change_property32(
                    PropMode::REPLACE,
                    window,
                    user_time,
                    AtomEnum::CARDINAL,
                    &[0],
                )
                .ok()?
        }
        .check()
        .ok()
    }

    // Asks the window manager to keep the mapped `window` off the task bar
    // and the pager and on every desktop, or to end that.
    pub(super) fn request_overlay_states(
        &self,
        window: u32,
        level: crate::WindowLevel,
    ) -> Option<()> {
        use x11rb::{
            connection::Connection,
            protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask},
        };

        let state = self.atom(b"_NET_WM_STATE")?;
        let [skip_taskbar, skip_pager, sticky] = self.overlay_states()?;
        // EWMH asks one or two states per request: 1 adds and 0 removes, and
        // the last 1 names an application as the source.
        let action = u32::from(level == crate::WindowLevel::Overlay);
        for pair in [[skip_taskbar, skip_pager], [sticky, 0]] {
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

    fn overlay_states(&self) -> Option<[u32; 3]> {
        let [skip_taskbar, skip_pager, sticky] = OVERLAY_STATES;
        Some([
            self.atom(skip_taskbar)?,
            self.atom(skip_pager)?,
            self.atom(sticky)?,
        ])
    }

    fn atom(&self, name: &[u8]) -> Option<u32> {
        use x11rb::protocol::xproto::ConnectionExt;

        let reply = self
            .connection
            .intern_atom(false, name)
            .ok()?
            .reply()
            .ok()?;
        Some(reply.atom)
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
