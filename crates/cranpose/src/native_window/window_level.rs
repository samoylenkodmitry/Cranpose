/// Where a desktop window stacks among the windows on the screen.
///
/// Wayland gives an application no say over where its windows stack, and
/// Android, iOS and the web draw a window's content inline.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum WindowLevel {
    /// Among the other windows, in the order the user brings them up.
    #[default]
    Normal,
    /// Above the windows at [`WindowLevel::Normal`]: Compose Desktop's
    /// `alwaysOnTop`.
    AlwaysOnTop,
    /// Above every other window, the menu bar, the Dock and the task bar
    /// included, for a picture that covers the screen, such as the
    /// selection of a screenshot. The window shows on every desktop space
    /// and has no task bar button.
    ///
    /// macOS shows it over another application's full-screen space only for
    /// an application with
    /// [`ApplicationPresence::Accessory`](crate::ApplicationPresence::Accessory).
    Overlay,
}
