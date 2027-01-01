//! The framework's part of the shaders that an app draws its meshes with.
//!
//! A page holds each text only when its app makes the material that needs it:
//! [`Volume::new`](super::Volume::new) and [`Shaded::new`](super::Shaded::new)
//! hand the texts over; the renderer, which joins the app's shader to
//! them, asks here. Every other build holds both.

use crate::framework_shaders::{MESH_SHADED_PRELUDE_WGSL, MESH_VOLUME_PRELUDE_WGSL};

macro_rules! prelude {
    ($(#[$doc:meta])* $text:ident, $link:ident, $slot:ident = $wgsl:ident;) => {
        #[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
        static $slot: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

        $(#[$doc])*
        pub fn $text() -> Option<&'static str> {
            #[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
            {
                $slot.get().copied()
            }
            #[cfg(not(all(target_arch = "wasm32", feature = "web-gpu-shaders")))]
            {
                Some($wgsl)
            }
        }

        #[inline]
        pub(super) fn $link() {
            #[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
            $slot.get_or_init(|| $wgsl);
        }
    };
}

prelude! {
    /// What stands before the shader of a [`Volume`](super::Volume). `None` in
    /// a page whose app has made none.
    volume, link_volume, VOLUME = MESH_VOLUME_PRELUDE_WGSL;
}
prelude! {
    /// What stands before the shader of a [`Shaded`](super::Shaded) surface.
    /// `None` in a page whose app has made none.
    shaded, link_shaded, SHADED = MESH_SHADED_PRELUDE_WGSL;
}
