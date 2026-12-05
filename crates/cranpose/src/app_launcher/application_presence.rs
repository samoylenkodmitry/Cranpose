/// How a desktop application shows itself while it runs.
///
/// Android, iOS and the web decide this for the application and ignore it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ApplicationPresence {
    /// The application has a Dock icon and the menu bar on macOS. It ends
    /// when no window of it is left to show.
    #[default]
    Regular,
    /// The application has no Dock icon and no menu bar on macOS, and it
    /// shows in no application switcher. It keeps running with no window
    /// open: a tray icon or a global shortcut brings its windows
    /// up, and `cranpose_services::exit_app` ends it.
    ///
    /// Only an application without a Dock icon can show a window over
    /// another application's full-screen space on macOS. Windows and Linux
    /// keep a task bar button for each window it opens.
    Accessory,
}
