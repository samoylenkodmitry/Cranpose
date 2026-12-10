use cranpose::{WindowConfig, WindowState};
use cranpose_ui::Point;

use super::snap_to_pixel;

const WSZ_NATIVE_HOST_OFFSET_X: f32 = 640.0;
const WSZ_NATIVE_HOST_OFFSET_Y: f32 = 118.0;

#[derive(Clone, Copy)]
pub(super) struct WszWindowPlacement {
    pub(super) title: &'static str,
    pub(super) initial_position: WszInitialWindowPosition,
    pub(super) state: WindowState,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum WszInitialWindowPosition {
    Host(Point),
    Screen(Point),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct WszWindowPlaces {
    pub(super) main: WszInitialWindowPosition,
    pub(super) equalizer: WszInitialWindowPosition,
    pub(super) playlist: WszInitialWindowPosition,
}

pub(super) fn native_wsz_windows_available() -> bool {
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "android"),
        not(target_os = "ios")
    ))]
    {
        std::env::var_os("CRANPOSE_WSZ_INLINE").is_none()
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
    {
        false
    }
}

pub(super) fn wsz_window_config(placement: WszWindowPlacement) -> WindowConfig {
    let state_size = placement.state.size();
    let config = WindowConfig::borderless(placement.title, state_size.width, state_size.height);
    let config = match placement.initial_position {
        WszInitialWindowPosition::Host(position) => config.with_host_window_position(
            snap_to_pixel(position.x + WSZ_NATIVE_HOST_OFFSET_X),
            snap_to_pixel(position.y + WSZ_NATIVE_HOST_OFFSET_Y),
        ),
        WszInitialWindowPosition::Screen(position) => {
            config.with_position(snap_to_pixel(position.x), snap_to_pixel(position.y))
        }
    };
    config
        .with_transparent(false)
        .with_resizable(false)
        .with_visible(true)
        .with_state(placement.state)
}
