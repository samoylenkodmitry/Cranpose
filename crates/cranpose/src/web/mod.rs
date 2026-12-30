//! Web runtime for Compose applications.
//!
//! This module provides the web event loop implementation using wasm-bindgen and WebGPU.

#[cfg(target_arch = "wasm32")]
pub(crate) mod accessibility;
pub(crate) mod accessibility_attributes;
#[cfg(target_arch = "wasm32")]
pub(crate) mod accessibility_options;
pub(crate) mod accessibility_order;
#[cfg(target_arch = "wasm32")]
mod backend_host;
#[cfg(target_arch = "wasm32")]
mod backend_preference;
pub(crate) mod canvas_layout;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
mod canvas_presenter;
#[cfg(target_arch = "wasm32")]
pub(crate) mod canvas_watch;
#[cfg(target_arch = "wasm32")]
pub(crate) mod clipboard;
#[cfg(target_arch = "wasm32")]
mod context_click;
#[cfg(target_arch = "wasm32")]
pub(crate) mod cursor;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
pub(crate) mod device_loss;
#[cfg(target_arch = "wasm32")]
mod dom_listeners;
#[cfg(target_arch = "wasm32")]
pub(crate) mod drop;
#[cfg(target_arch = "wasm32")]
pub(crate) mod event_loop;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
mod first_screen_glsl;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
mod first_screen_webgpu;
pub(crate) mod floating_window;
#[cfg(target_arch = "wasm32")]
pub(crate) mod frame_host;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
mod gpu_cache;
#[cfg(target_arch = "wasm32")]
mod heap;
#[cfg(target_arch = "wasm32")]
pub(crate) mod history;
#[cfg(target_arch = "wasm32")]
pub(crate) mod host_surface;
#[cfg(target_arch = "wasm32")]
pub(crate) mod idle_work;
#[cfg(target_arch = "wasm32")]
mod keys;
#[cfg(target_arch = "wasm32")]
pub(crate) mod lifecycle;
#[cfg(target_arch = "wasm32")]
mod no_gpu;
#[cfg(target_arch = "wasm32")]
pub(crate) mod number_text;
#[cfg(target_arch = "wasm32")]
pub(crate) mod passkeys;
#[cfg(target_arch = "wasm32")]
mod paste;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
pub(crate) mod pipeline_landing;
#[cfg(all(target_arch = "wasm32", feature = "renderer-pixels"))]
mod pixels_presenter;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    target_arch = "wasm32",
    target_os = "unknown"
))]
pub(crate) mod player;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    target_arch = "wasm32",
    target_os = "unknown"
))]
mod player_fetch;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    target_arch = "wasm32",
    target_os = "unknown"
))]
mod player_mse;
#[cfg(target_arch = "wasm32")]
pub(crate) mod pointer;
#[cfg(target_arch = "wasm32")]
pub(crate) mod power;
#[cfg(target_arch = "wasm32")]
pub(crate) mod renderer;
#[cfg(target_arch = "wasm32")]
pub(crate) mod services;
pub(crate) mod surface_scale;
#[cfg(target_arch = "wasm32")]
mod task;
#[cfg(target_arch = "wasm32")]
pub(crate) mod text_input;
pub(crate) mod text_span;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    target_arch = "wasm32",
    target_os = "unknown"
))]
pub(crate) mod video_converter;
#[cfg(all(feature = "webview", target_arch = "wasm32"))]
pub(crate) mod webview;
#[cfg(all(target_arch = "wasm32", feature = "renderer-wgpu"))]
mod wgpu_host;
pub(crate) mod wheel;

#[cfg(target_arch = "wasm32")]
pub use event_loop::*;
#[cfg(target_arch = "wasm32")]
pub use heap::Heap;
