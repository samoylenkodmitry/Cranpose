//! Ink that takes light or dark from what lies behind it, as the labels of
//! native glass do.

use std::sync::OnceLock;

use crate::{RuntimeShader, SubstrateSpec, runtime_shader_registry::LIQUID_VIBRANCY};

/// One of the two passes that draw ink over a backdrop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackdropInkPass {
    /// A backdrop effect that fills a layer with ink. The ink is light where
    /// the mean of the backdrop is dark, and dark where it is light.
    Ink,
    /// A render effect of the content, whose layer blends with
    /// [`BlendMode::DstOut`](crate::BlendMode::DstOut): it cuts the ink of the
    /// layer below to the content.
    Cut,
}

/// The shader of `pass`, whose uniforms the caller still sets. Each pass is
/// configured once, so every layer that draws it shares one pipeline.
pub fn backdrop_ink_shader(pass: BackdropInkPass) -> RuntimeShader {
    static SHADERS: [OnceLock<RuntimeShader>; 2] = [OnceLock::new(), OnceLock::new()];
    SHADERS[pass as usize]
        .get_or_init(|| {
            let mut shader = RuntimeShader::of_framework(&LIQUID_VIBRANCY);
            shader.set_position_independent(true);
            shader.set_float(0, INK_GAIN);
            shader.set_override(
                "VIBRANCY_MASK",
                f64::from(matches!(pass, BackdropInkPass::Cut)),
            );
            shader.set_batched_source(true);
            shader.set_substrates(match pass {
                BackdropInkPass::Ink => &[SubstrateSpec::Mean],
                BackdropInkPass::Cut => &[],
            });
            shader
        })
        .clone()
}

/// The share of its luminance that dark ink takes from the backdrop.
pub const INK_GAIN: f32 = 0.9;

/// The effect of `pass` for a layer of `size`, in dp.
pub fn backdrop_ink_effect(pass: BackdropInkPass, size: crate::Size) -> crate::RenderEffect {
    let mut shader = backdrop_ink_shader(pass);
    shader.set_float4(0, INK_GAIN, size.width, size.height, 1.0);
    if pass == BackdropInkPass::Cut {
        // No part is selected. The shader still divides by the size of one.
        shader.set_float4(4, 0.5, 0.5, 1.0, 1.0);
    }
    crate::RenderEffect::runtime_shader(shader)
}
