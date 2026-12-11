//! Host-side bridge for declarative [`Modifier::window`](crate::WindowModifierExt::window)
//! declarations.
//!
//! External platform shells and operating-system compositors instantiate one
//! [`WindowHost`], enter [`WindowHost::in_scope`] whenever composing or updating
//! an [`AppShell`](cranpose_app_shell::AppShell), synchronize declared
//! [`HostWindow`] records with secondary shell surfaces via
//! `AppShell::add_window_surface` and `AppShell::remove_window_surface`, and
//! wrap pointer presses in [`WindowHost::with_interaction`] so
//! [`Modifier::window_drag_area`](crate::WindowModifierExt::window_drag_area)
//! and [`Modifier::window_resize_area`](crate::WindowModifierExt::window_resize_area)
//! trigger native window moves and resizes without duplicating hit-testing.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui::{Point, Size};

use crate::native_window::{
    NativeWindowPositionOrigin, NativeWindowRegistry, NativeWindowRequest, WindowFocus, WindowId,
    WindowLevel, WindowResizeDirection, WindowState, has_native_window_requests,
    native_window_requests, with_native_window_drag_handler, with_native_window_registry,
};

/// Registry capturing [`Modifier::window`](crate::WindowModifierExt::window)
/// declarations for a single composition hosted outside Cranpose's built-in
/// desktop launcher.
#[derive(Clone, Default)]
pub struct WindowHost {
    registry: Rc<NativeWindowRegistry>,
}

impl WindowHost {
    /// Creates an empty window registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `f` with this host bound as the active declaration registry on the
    /// current UI thread.
    pub fn in_scope<R>(&self, f: impl FnOnce() -> R) -> R {
        with_native_window_registry(&self.registry, f)
    }

    /// Runs `f` with window move and resize request callbacks bound for
    /// [`Modifier::window_drag_area`](crate::WindowModifierExt::window_drag_area)
    /// and [`Modifier::window_resize_area`](crate::WindowModifierExt::window_resize_area).
    pub fn with_interaction<R>(
        &self,
        on_drag: impl Fn() -> bool + 'static,
        on_resize: impl Fn(WindowResizeDirection) + 'static,
        f: impl FnOnce() -> R,
    ) -> R {
        with_native_window_drag_handler(Rc::new(on_drag), Rc::new(on_resize), f)
    }

    /// Returns whether at least one declarative window is currently registered.
    pub fn has_windows(&self) -> bool {
        has_native_window_requests(&self.registry)
    }

    /// Returns whether `id` matches a currently registered declarative window.
    pub fn contains(&self, id: NodeId) -> bool {
        self.registry.declares(WindowId::from_node(id))
    }

    /// Returns a snapshot of every currently registered declarative window.
    pub fn windows(&self) -> Vec<HostWindow> {
        native_window_requests(&self.registry)
            .into_iter()
            .map(|inner| HostWindow { inner })
            .collect()
    }
}

/// Snapshot of a declarative window registered via
/// [`Modifier::window`](crate::WindowModifierExt::window).
#[derive(Clone)]
pub struct HostWindow {
    inner: NativeWindowRequest,
}

impl HostWindow {
    /// Returns the composition node identifier paired with `RootId::Window`.
    pub fn id(&self) -> NodeId {
        self.inner.key.node()
    }

    /// Returns a monotonic revision bumped whenever the modifier updates.
    pub fn revision(&self) -> u64 {
        self.inner.revision
    }

    /// Returns the declared window title.
    pub fn title(&self) -> &str {
        &self.inner.options.title
    }

    /// Returns the requested logical content size.
    pub fn requested_size(&self) -> Size {
        Size::new(self.inner.options.width, self.inner.options.height)
    }

    /// Returns the requested outer logical position when specified.
    pub fn requested_position(&self) -> Option<Point> {
        self.inner
            .options
            .x
            .zip(self.inner.options.y)
            .map(|(x, y)| Point::new(x, y))
    }

    /// Returns whether [`Self::requested_position`] is relative to the primary
    /// host window instead of absolute screen coordinates.
    pub fn is_host_relative(&self) -> bool {
        self.inner.options.position_origin == NativeWindowPositionOrigin::HostWindow
    }

    /// Returns whether the host should draw window chrome around the surface.
    pub fn decorations(&self) -> bool {
        self.inner.options.decorations
    }

    /// Returns whether the window surface should blend transparently.
    pub fn transparent(&self) -> bool {
        self.inner.options.transparent
    }

    /// Returns whether the host should render a drop shadow behind the window.
    pub fn shadow(&self) -> bool {
        self.inner.options.shadow
    }

    /// Returns whether interactive resizing is permitted.
    pub fn resizable(&self) -> bool {
        self.inner.options.resizable
    }

    /// Returns whether the window should be shown on screen.
    pub fn visible(&self) -> bool {
        self.inner.options.visible
    }

    /// Returns the requested stacking band.
    pub fn level(&self) -> WindowLevel {
        self.inner.options.level
    }

    /// Returns the initial keyboard focus policy.
    pub fn focus(&self) -> WindowFocus {
        self.inner.options.focus
    }

    /// Returns the optional minimum logical content size.
    pub fn min_size(&self) -> Option<Size> {
        match (self.inner.options.min_width, self.inner.options.min_height) {
            (None, None) => None,
            (w, h) => Some(Size::new(w.unwrap_or(0.0), h.unwrap_or(0.0))),
        }
    }

    /// Returns the optional maximum logical content size.
    pub fn max_size(&self) -> Option<Size> {
        match (self.inner.options.max_width, self.inner.options.max_height) {
            (None, None) => None,
            (w, h) => Some(Size::new(
                w.unwrap_or(f32::INFINITY),
                h.unwrap_or(f32::INFINITY),
            )),
        }
    }

    /// Returns the bound [`WindowState`], when the caller supplied one.
    pub fn state(&self) -> Option<WindowState> {
        self.inner.state
    }

    /// Updates the content layout size read during the next measure pass and
    /// synchronizes the bound [`WindowState`]'s content size.
    pub fn set_layout_size(&self, size: Size) {
        self.inner.root.set_size(size);
        if let Some(state) = self.inner.state {
            state.set_size(size);
        }
    }

    /// Records the outer logical window frame size (including decorations) on
    /// the bound [`WindowState`].
    pub fn set_frame_size(&self, size: Size) {
        if let Some(state) = self.inner.state {
            state.set_frame_size(size);
        }
    }

    /// Updates whether the host has presented a frame for this window.
    pub fn set_presented(&self, presented: bool) {
        if let Some(state) = self.inner.state {
            state.set_presented(presented);
        }
    }

    /// Reports an outer-window move initiated by the host compositor.
    pub fn notify_moved(&self, x: f32, y: f32) {
        if let Some(state) = self.inner.state {
            state.set_position(Some(Point::new(x, y)));
        }
        if let Some(on_moved) = &self.inner.events.on_moved {
            on_moved(x, y);
        }
    }

    /// Reports a content-size resize initiated by the host compositor.
    pub fn notify_resized(&self, width: f32, height: f32) {
        self.set_layout_size(Size::new(width, height));
        if let Some(on_resized) = &self.inner.events.on_resized {
            on_resized(width, height);
        }
    }

    /// Reports that the user requested to close this window.
    pub fn notify_close_requested(&self) {
        if let Some(on_close_requested) = &self.inner.events.on_close_requested {
            on_close_requested();
        }
    }
}
