// The surface a window presents to. Under X11 a Vulkan surface takes an X
// connection of its own: the driver reads the present events of a surface
// from the connection that names it, and on the event loop's connection each
// of those events also woke the loop, which then found nothing to read.

use std::sync::Arc;

use winit::window::Window;

// Makes the surface `window` presents to through `adapter` of `instance`.
pub(super) fn create_window_surface(
    instance: &wgpu::Instance,
    adapter: &wgpu::Adapter,
    window: &Arc<dyn Window>,
) -> Result<wgpu::Surface<'static>, wgpu::CreateSurfaceError> {
    #[cfg(all(feature = "desktop-x11", target_os = "linux"))]
    if adapter.get_info().backend == wgpu::Backend::Vulkan
        && let Some(target) = x11::PresentTarget::of(window)
    {
        return instance.create_surface(target);
    }
    #[cfg(not(all(feature = "desktop-x11", target_os = "linux")))]
    let _ = adapter;
    instance.create_surface(Arc::clone(window))
}

#[cfg(all(feature = "desktop-x11", target_os = "linux"))]
mod x11 {
    #![expect(
        unsafe_code,
        reason = "raw handles of an X connection the process keeps open for good"
    )]

    use std::{num::NonZeroU32, ptr::NonNull, sync::Arc, sync::OnceLock};

    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
        RawWindowHandle, WindowHandle, XcbDisplayHandle, XcbWindowHandle,
    };
    use winit::window::Window;
    use x11rb::xcb_ffi::XCBConnection;

    // The X connection the window surfaces of the process present on, and
    // its screen: opened with the first surface and never closed, so every
    // handle borrowed from it stays valid; `None` when it did not open.
    static PRESENT_CONNECTION: OnceLock<Option<(XCBConnection, i32)>> = OnceLock::new();

    // An X11 window as a surface target on the present connection. It holds
    // the window, which the surface then keeps for as long as it lives.
    pub(super) struct PresentTarget {
        _window: Arc<dyn Window>,
        id: NonZeroU32,
        connection: &'static XCBConnection,
        screen: i32,
    }

    impl PresentTarget {
        // `window` on the present connection; `None` for a window of
        // another display server or when that connection does not open.
        pub(super) fn of(window: &Arc<dyn Window>) -> Option<Self> {
            let id = match window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok()?,
                RawWindowHandle::Xcb(handle) => handle.window.get(),
                _ => return None,
            };
            let (connection, screen) = PRESENT_CONNECTION
                .get_or_init(|| {
                    let (connection, screen) = XCBConnection::connect(None).ok()?;
                    Some((connection, i32::try_from(screen).ok()?))
                })
                .as_ref()?;
            Some(Self {
                _window: Arc::clone(window),
                id: NonZeroU32::new(id)?,
                connection,
                screen: *screen,
            })
        }
    }

    impl HasWindowHandle for PresentTarget {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let raw = RawWindowHandle::Xcb(XcbWindowHandle::new(self.id));
            // SAFETY: `self._window` keeps the X window alive while the
            // borrow lasts.
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    impl HasDisplayHandle for PresentTarget {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            let connection = NonNull::new(self.connection.get_raw_xcb_connection())
                .ok_or(HandleError::Unavailable)?;
            let raw = RawDisplayHandle::Xcb(XcbDisplayHandle::new(Some(connection), self.screen));
            // SAFETY: the present connection is never closed.
            Ok(unsafe { DisplayHandle::borrow_raw(raw) })
        }
    }
}
