//! The displays attached to the desktop: where each one sits in the
//! coordinates windows are placed in, and how many physical pixels it shows
//! per logical pixel.
//!
//! Platforms: the macOS, Windows and Linux desktop shells register a backend
//! that reads the displays at each call. Android, iOS, watchOS and the web
//! report none: an app there draws on the one display it was given.

use std::sync::Arc;

use crate::registry::ServiceRegistry;

/// The system's id of a display: the `CGDirectDisplayID` on macOS, the
/// monitor handle on Windows, the RandR CRTC on X11 and the output on
/// Wayland. It stays the same while the display stays attached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScreenId(u64);

impl ScreenId {
    /// The display the system names `id`.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The system's number for the display.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// One display attached to the desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// The system's id of the display.
    pub id: ScreenId,
    /// The left edge in logical pixels of the desktop's coordinate space,
    /// the one a window position is given in.
    pub x: f32,
    /// The top edge in logical pixels of the desktop's coordinate space.
    pub y: f32,
    /// The width in logical pixels.
    pub width: f32,
    /// The height in logical pixels.
    pub height: f32,
    /// Physical pixels per logical pixel: 2 on a Retina display.
    pub scale: f32,
}

/// Platform backend behind [`screens`].
pub trait Screens: Send + Sync {
    /// The displays attached now.
    fn screens(&self) -> Vec<Screen>;
}

static PLATFORM_SCREENS: ServiceRegistry<dyn Screens> = ServiceRegistry::new();

/// Installs the platform [`Screens`] backend.
pub fn set_platform_screens(backend: Arc<dyn Screens>) {
    PLATFORM_SCREENS.set(backend);
}

/// Removes the installed platform [`Screens`] backend.
pub fn clear_platform_screens() {
    PLATFORM_SCREENS.clear();
}

/// The displays attached to the desktop now, read at each call; empty where
/// the platform has no backend. Call it from the main thread: the desktop
/// shells read the displays through their windowing system.
pub fn screens() -> Vec<Screen> {
    PLATFORM_SCREENS
        .get()
        .map_or_else(Vec::new, |backend| backend.screens())
}
