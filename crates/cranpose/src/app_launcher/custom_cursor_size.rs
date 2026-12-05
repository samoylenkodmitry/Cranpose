/// How big an app's own cursor images appear when the person has enlarged the
/// system pointer.
///
/// Platforms disagree here. macOS enlarges every cursor by its accessibility
/// pointer size, an app's own images included, and so do browsers on it, which
/// hand a CSS cursor image to the system. Windows, X11 and Wayland enlarge
/// only their own cursors and show an app's image at its pixel size. Cranpose
/// evens this out on every platform, desktop and web: a custom cursor image is
/// taken as drawn one pixel to a logical point, and appears at the size chosen
/// here. Standard cursors follow the system whichever is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomCursorSize {
    /// Custom cursors grow with the system pointer, as the standard ones do.
    /// The default: the person enlarged the pointer to see it.
    #[default]
    FollowSystem,
    /// Custom cursors keep the size they were drawn at, every pixel of the
    /// image intact, however the system pointer is set.
    AsDrawn,
}
