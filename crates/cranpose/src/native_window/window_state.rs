use cranpose_core::MutableState;
use cranpose_ui::{Point, Size, composable};

/// Mutable position and size state for a declarative OS window, and whether
/// the window has a frame on the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowState {
    pub(super) position: MutableState<Option<Point>>,
    pub(super) size: MutableState<Size>,
    pub(super) frame: MutableState<Size>,
    pub(super) presented: MutableState<bool>,
}

impl WindowState {
    /// Returns the size of the whole window, title bar and borders included,
    /// in logical pixels.
    ///
    /// [`WindowState::size`] is the content, which is what a layout is given.
    /// This is what the window occupies on screen, which is what lines up
    /// against another window's edge. They are the same for a borderless
    /// window. Zero until the window is on screen.
    pub fn frame_size(self) -> Size {
        self.frame.get()
    }

    /// The size of the whole window, without subscribing to changes.
    pub fn frame_size_non_reactive(self) -> Size {
        self.frame.get_non_reactive()
    }

    /// Records the size of the whole window. The desktop sets it from the
    /// window itself; an application reads it.
    pub fn set_frame_size(self, frame: Size) {
        if self.frame.get_non_reactive() != frame {
            self.frame.set(frame);
        }
    }

    /// Returns the last known outer-window position in logical screen coordinates.
    pub fn position(self) -> Option<Point> {
        self.position.get()
    }

    /// Returns the last known outer-window position without subscribing to changes.
    pub fn position_non_reactive(self) -> Option<Point> {
        self.position.get_non_reactive()
    }

    /// Updates the stored outer-window position.
    pub fn set_position(self, position: Option<Point>) {
        if self.position.get_non_reactive() != position {
            self.position.set(position);
        }
    }

    /// Moves the stored outer-window position by a logical delta when a position is known.
    pub fn translate(self, dx: f32, dy: f32) {
        if let Some(position) = self.position_non_reactive() {
            self.set_position(Some(Point::new(position.x + dx, position.y + dy)));
        }
    }

    /// Returns the current content size in logical pixels.
    pub fn size(self) -> Size {
        self.size.get()
    }

    /// Returns the current content size without subscribing to changes.
    pub fn size_non_reactive(self) -> Size {
        self.size.get_non_reactive()
    }

    /// Updates the stored content size in logical pixels.
    pub fn set_size(self, size: Size) {
        if self.size.get_non_reactive() != size {
            self.size.set(size);
        }
    }

    /// Whether the window has presented a frame since it was last shown.
    ///
    /// A window comes up a few frames after it is declared, and the desktop
    /// cannot present to it before it is on the screen. Content that moves
    /// from one window into a new one can wait for this before it leaves the
    /// old window, so the user never sees it in neither.
    pub fn presented(self) -> bool {
        self.presented.get()
    }

    /// Whether the window has presented a frame, without subscribing to changes.
    pub fn presented_non_reactive(self) -> bool {
        self.presented.get_non_reactive()
    }

    /// Records whether the window has a frame on the screen. The desktop sets
    /// it after a present and clears it when the window is hidden or let go,
    /// which can be after the composition that remembered the state is gone;
    /// a state that is gone is left alone.
    pub fn set_presented(self, presented: bool) {
        if self.presented.is_alive() && self.presented.get_non_reactive() != presented {
            self.presented.set(presented);
        }
    }

    /// A window's states, for code that remembers the window itself.
    ///
    /// Call it inside a `remember`, either through [`rememberWindowState`] or
    /// as one field of a larger holder that is remembered whole; the states
    /// then belong to that slot. Called straight from a composable body it
    /// makes a new window state every pass, as in Kotlin.
    pub fn new(width: f32, height: f32) -> Self {
        Self::sized(None, Size::new(width, height))
    }

    /// Like [`WindowState::new`], with the window first placed at the given
    /// screen position.
    pub fn placed_at(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::sized(Some(Point::new(x, y)), Size::new(width, height))
    }

    fn sized(position: Option<Point>, size: Size) -> Self {
        Self {
            position: cranpose_core::mutableStateOf(position),
            size: cranpose_core::mutableStateOf(size),
            frame: cranpose_core::mutableStateOf(size),
            presented: cranpose_core::mutableStateOf(false),
        }
    }
}

/// Remembers native-window position and size across recompositions.
#[composable]
#[track_caller]
pub fn rememberWindowState(width: f32, height: f32) -> WindowState {
    cranpose_core::remember(move || WindowState::new(width, height)).with(|state| *state)
}

/// Remembers native-window position and size across recompositions, with the
/// window first placed at the given screen position.
#[composable]
#[track_caller]
pub fn rememberWindowStateAt(x: f32, y: f32, width: f32, height: f32) -> WindowState {
    cranpose_core::remember(move || WindowState::placed_at(x, y, width, height))
        .with(|state| *state)
}
