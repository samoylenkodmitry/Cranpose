use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

use crate::{
    RuntimeShader,
    space::{Light, Multisample},
};

/// The framework's own runtime shader sources. A renderer rebuilds the
/// pipelines its last launch drew the first screen with from these, matched
/// by [`crate::runtime_shader_source_hash`], before the app builds them.
pub static BUILTIN_RUNTIME_SHADER_SOURCES: [&str; 9] = [
    crate::LIQUID_GLASS_WGSL,
    crate::GRADIENT_BLUR_WGSL,
    crate::GRADIENT_CUT_MASK_WGSL,
    crate::ROUNDED_ALPHA_MASK_WGSL,
    crate::GRADIENT_FADE_DST_OUT_WGSL,
    crate::LIQUID_VIBRANCY_WGSL,
    crate::LIQUID_TAB_LIGHTING_WGSL,
    crate::LIQUID_CONTROL_CONTENT_WGSL,
    crate::LIQUID_FLOATING_LIGHTING_WGSL,
];

static REQUESTED: Mutex<Vec<RuntimeShader>> = Mutex::new(Vec::new());
static REQUESTED_COUNT: AtomicUsize = AtomicUsize::new(0);

/// A 3D scene pass or material shader to compile ahead of its first visible
/// frame through [`request_scene_warm_ups`].
#[derive(Clone, Debug)]
pub enum SceneWarmUp {
    /// Fixed scene pipelines for a stage with `light` and `multisample`.
    Stage {
        /// The light configuration of the stage, if any.
        light: Option<Light>,
        /// The multisample level of the stage.
        multisample: Multisample,
    },
    /// A shaded surface shader (`Material::Shaded`) for a stage with `light`,
    /// `multisample`, and surface opacity (`solid`).
    Shaded {
        /// Shared WGSL shader source matching the `Arc<str>` held by `Shaded::shader`.
        shader: Arc<str>,
        /// The light configuration of the stage, if any.
        light: Option<Light>,
        /// The multisample level of the stage.
        multisample: Multisample,
        /// Whether surfaces using this shader are opaque (`MeshSurface::solid`).
        solid: bool,
    },
    /// A volume shader (`Material::Volume`) for a stage with `multisample`.
    Volume {
        /// Shared WGSL shader source matching the `Arc<str>` held by `Volume::shader`.
        shader: Arc<str>,
        /// The multisample level of the stage.
        multisample: Multisample,
    },
}

impl PartialEq for SceneWarmUp {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Stage { light, multisample },
                Self::Stage {
                    light: o_light,
                    multisample: o_ms,
                },
            ) => light == o_light && multisample == o_ms,
            (
                Self::Shaded {
                    shader,
                    light,
                    multisample,
                    solid,
                },
                Self::Shaded {
                    shader: o_shader,
                    light: o_light,
                    multisample: o_ms,
                    solid: o_solid,
                },
            ) => {
                Arc::ptr_eq(shader, o_shader)
                    && light == o_light
                    && multisample == o_ms
                    && solid == o_solid
            }
            (
                Self::Volume {
                    shader,
                    multisample,
                },
                Self::Volume {
                    shader: o_shader,
                    multisample: o_ms,
                },
            ) => Arc::ptr_eq(shader, o_shader) && multisample == o_ms,
            _ => false,
        }
    }
}

static REQUESTED_SCENES: Mutex<Vec<SceneWarmUp>> = Mutex::new(Vec::new());
static REQUESTED_SCENE_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Asks every renderer to compile the scene pipelines and app shaders named by
/// `requests` ahead of their first visible frame.
///
/// Duplicate requests are ignored. A renderer created later compiles every
/// request made before it.
pub fn request_scene_warm_ups(requests: impl IntoIterator<Item = SceneWarmUp>) {
    let mut requested = REQUESTED_SCENES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for request in requests {
        if !requested.contains(&request) {
            requested.push(request);
        }
    }
    REQUESTED_SCENE_COUNT.store(requested.len(), Ordering::Release);
}

/// The scene warm-up requests added after the first `seen`, in request order.
pub fn scene_warm_ups_after(seen: usize) -> Vec<SceneWarmUp> {
    if REQUESTED_SCENE_COUNT.load(Ordering::Acquire) <= seen {
        return Vec::new();
    }
    let requested = REQUESTED_SCENES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    requested
        .get(seen..)
        .map_or_else(Vec::new, <[SceneWarmUp]>::to_vec)
}

/// Asks every renderer to compile the pipelines of `shaders` on its
/// background compiler, before a frame needs them.
///
/// Call it where an app first builds what draws them, such as a widget's
/// first composition, so the pipelines are ready before that widget's
/// effect first draws, and an app compiles nothing for effects it never
/// builds. A shader requested twice is kept once. A renderer created later,
/// as after an Android surface loss, compiles every request made before it.
pub fn request_shader_warm_ups(shaders: impl IntoIterator<Item = RuntimeShader>) {
    let mut requested = REQUESTED.lock().unwrap_or_else(PoisonError::into_inner);
    for shader in shaders {
        if !requested.contains(&shader) {
            requested.push(shader);
        }
    }
    REQUESTED_COUNT.store(requested.len(), Ordering::Release);
}

/// The shaders requested after the first `seen`, in the order they were
/// requested: a renderer passes how many it has already queued.
pub fn shader_warm_ups_after(seen: usize) -> Vec<RuntimeShader> {
    if REQUESTED_COUNT.load(Ordering::Acquire) <= seen {
        return Vec::new();
    }
    let requested = REQUESTED.lock().unwrap_or_else(PoisonError::into_inner);
    requested
        .get(seen..)
        .map_or_else(Vec::new, <[RuntimeShader]>::to_vec)
}

#[cfg(test)]
#[path = "tests/shader_warm_up_tests.rs"]
mod tests;
