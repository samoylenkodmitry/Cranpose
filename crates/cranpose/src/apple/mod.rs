#[cfg(any(
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    all(
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        target_os = "macos"
    )
))]
pub(crate) mod app_icon;
#[cfg(any(
    all(
        feature = "ios",
        any(feature = "renderer-wgpu", feature = "video"),
        target_os = "ios"
    ),
    all(feature = "watchos", target_os = "watchos")
))]
pub(crate) mod audio_session;
#[cfg(all(
    feature = "call-ui",
    any(
        all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
        all(
            feature = "desktop-shell",
            feature = "renderer-wgpu",
            target_os = "macos"
        )
    )
))]
pub(crate) mod call_ui;
#[cfg(any(
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    all(
        feature = "camera-desktop",
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        target_os = "macos"
    )
))]
pub(crate) mod camera;
#[cfg(feature = "contacts")]
pub(crate) mod contacts;
#[cfg(all(
    feature = "device-auth",
    feature = "ios",
    feature = "renderer-wgpu",
    target_os = "ios"
))]
pub(crate) mod device_auth;
#[cfg(any(
    test,
    all(
        feature = "device-auth",
        feature = "ios",
        feature = "renderer-wgpu",
        target_os = "ios"
    )
))]
pub(crate) mod device_auth_codes;
#[cfg(all(
    feature = "device-motion",
    any(
        all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
        all(feature = "watchos", target_os = "watchos")
    )
))]
pub(crate) mod device_motion;
#[cfg(feature = "location")]
pub(crate) mod location;
#[cfg(all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"))]
pub(crate) mod media_route;
#[cfg(any(
    all(
        feature = "media-backend",
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        target_os = "macos"
    ),
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios")
))]
pub(crate) mod media_source;
#[cfg(any(
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    all(feature = "watchos", target_os = "watchos")
))]
pub(crate) mod microphone;
#[cfg(any(
    all(feature = "ios", target_os = "ios"),
    all(feature = "watchos", target_os = "watchos")
))]
pub(crate) mod mobile;
#[cfg(any(
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    all(
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        target_os = "macos"
    )
))]
pub(crate) mod network;
#[cfg(any(
    all(
        feature = "media-backend",
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        target_os = "macos"
    ),
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios")
))]
pub(crate) mod now_playing;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    any(target_os = "macos", target_os = "ios")
))]
pub(crate) mod nv12_converter;
#[cfg(all(
    feature = "passkeys",
    any(
        all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
        all(
            feature = "desktop-shell",
            feature = "renderer-wgpu",
            target_os = "macos"
        )
    )
))]
pub(crate) mod passkeys;
#[cfg(all(feature = "video", any(target_os = "macos", target_os = "ios")))]
pub(crate) mod player;
#[cfg(all(feature = "video", any(target_os = "macos", target_os = "ios")))]
mod player_media;
#[cfg(all(feature = "video", feature = "ios", target_os = "ios"))]
mod player_route;
#[cfg(all(feature = "video", any(target_os = "macos", target_os = "ios")))]
mod player_source;
#[cfg(all(
    feature = "screen-capture-desktop",
    feature = "desktop-shell",
    feature = "renderer-wgpu",
    target_os = "macos"
))]
pub(crate) mod screen_capture;
#[cfg(all(
    feature = "speech",
    any(
        all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
        all(
            feature = "desktop-shell",
            feature = "renderer-wgpu",
            target_os = "macos"
        )
    )
))]
pub(crate) mod speech;
#[cfg(any(
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    all(
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        target_os = "macos"
    )
))]
pub(crate) mod thermal;
#[cfg(all(
    feature = "wearable",
    any(
        all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
        all(feature = "watchos", target_os = "watchos")
    )
))]
pub(crate) mod wearable;

#[cfg(all(
    feature = "renderer-wgpu",
    any(
        all(target_os = "ios", feature = "ios"),
        all(target_os = "macos", feature = "desktop-shell")
    )
))]
pub(crate) mod notifier;
