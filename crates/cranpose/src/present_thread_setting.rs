//! What the `CRANPOSE_PRESENT_THREAD` diagnostic asks of a window: present
//! its frames on a thread of its own, on the loop that composes them, or as
//! the platform's own rule decides.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresentThreadSetting {
    Thread,
    Inline,
    Auto,
}

impl PresentThreadSetting {
    // `1`, `true` or `on` asks for the thread, `0`, `false` or `off` for the
    // loop, and any other value for the platform's rule. `None` when unset.
    pub(crate) fn parse(value: Option<&str>) -> Option<Self> {
        Some(match value?.trim() {
            "1" | "true" | "on" => Self::Thread,
            "0" | "false" | "off" => Self::Inline,
            _ => Self::Auto,
        })
    }

    #[cfg(any(
        all(feature = "desktop-shell", feature = "renderer-wgpu"),
        all(feature = "android", feature = "renderer-wgpu", target_os = "android")
    ))]
    pub(crate) fn read() -> Option<Self> {
        cranpose_core::DIAGNOSTICS.present_thread.with(Self::parse)
    }
}
