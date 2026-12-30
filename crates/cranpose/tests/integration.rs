mod combined_clickable_and_lottie;
mod declared_capabilities;
#[cfg(feature = "framebuffer")]
mod framebuffer;
#[cfg(feature = "framebuffer")]
mod glyph_ink;
mod host_effects;
#[cfg(all(target_os = "ios", feature = "ios", feature = "renderer-wgpu"))]
mod ios_notifications;
mod ios_scene_static;
mod java_natives;
mod prelude_surface;
#[cfg(feature = "preview")]
mod recomposition_inspection;
#[cfg(feature = "localization")]
mod system_languages;
#[cfg(feature = "watchos")]
mod watchos;

#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod embedded_view;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod external_frames;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod gpu_support;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod guest_view;
#[cfg(feature = "renderer-pixels")]
mod native_view;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod paste_observers;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "linux"
    )
))]
mod player_surface;
#[cfg(feature = "video")]
mod player_test_support;
#[cfg(feature = "video")]
mod player_ui_integration;
#[cfg(feature = "video")]
mod player_view;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod shared_gpu_owner;
