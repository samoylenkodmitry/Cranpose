use std::sync::OnceLock;

use crate::{
    GLASS_ACTIVITY_UNIFORM, GLASS_FOREGROUND_CONTENT_UNIFORM, GLASS_RESTING_TINT_UNIFORM,
    LIQUID_GLASS_WGSL, RenderEffect, RuntimeShader,
};

const CONTENT_MASK_UNIFORM: usize = 112;
const OPTICAL_STAGE_UNIFORM: usize = 147;
const ONE_BITS: u32 = 1.0_f32.to_bits();
const TWO_BITS: u32 = 2.0_f32.to_bits();

static LIQUID_GLASS_SOURCE_HASH: OnceLock<u64> = OnceLock::new();

fn uniform(shader: &RuntimeShader, index: usize) -> f32 {
    shader.uniforms().get(index).copied().unwrap_or(0.0)
}

pub(crate) fn matches_shader_source(
    shader: &RuntimeShader,
    expected_source: &str,
    cached_hash: &OnceLock<u64>,
) -> bool {
    let source = shader.source();
    if std::ptr::eq(source.as_ptr(), expected_source.as_ptr())
        && source.len() == expected_source.len()
    {
        return true;
    }
    let expected = *cached_hash.get_or_init(|| RuntimeShader::new(expected_source).source_hash());
    shader.source_hash() == expected && source == expected_source
}

/// Reports whether `shader` uses the built-in liquid-glass WGSL program.
pub fn is_liquid_glass_shader(shader: &RuntimeShader) -> bool {
    matches_shader_source(shader, LIQUID_GLASS_WGSL, &LIQUID_GLASS_SOURCE_HASH)
}

/// Reports whether `shader` is the built-in liquid-glass content mask. It scales
/// input alpha by coverage and activity, leaving an empty layer transparent.
pub fn is_liquid_glass_content_mask(shader: &RuntimeShader) -> bool {
    is_liquid_glass_shader(shader) && uniform(shader, CONTENT_MASK_UNIFORM) > 0.5
}

/// Returns the terminal liquid-glass shader when `effect` is drained
/// (`activity <= 0`) with a finite opaque resting tint (`a == 1`). Such an
/// effect ignores every backdrop pixel.
pub fn opaque_resting_liquid_glass(effect: &RenderEffect) -> Option<&RenderEffect> {
    let (terminal, shader) = match effect {
        RenderEffect::Shader { shader } => (effect, shader),
        RenderEffect::Chain { first, second }
            if matches!(first.as_ref(), RenderEffect::Blur { .. }) =>
        {
            match second.as_ref() {
                RenderEffect::Shader { shader } => (second.as_ref(), shader),
                _ => return None,
            }
        }
        _ => return None,
    };
    if !is_liquid_glass_shader(shader) || !shader.substrates().is_empty() {
        return None;
    }
    if uniform(shader, CONTENT_MASK_UNIFORM) > 0.5
        || uniform(shader, GLASS_FOREGROUND_CONTENT_UNIFORM) > 0.5
    {
        return None;
    }
    let optical_stage = uniform(shader, OPTICAL_STAGE_UNIFORM).to_bits();
    if matches!(optical_stage, ONE_BITS | TWO_BITS) {
        return None;
    }
    if uniform(shader, GLASS_ACTIVITY_UNIFORM) > 0.0 {
        return None;
    }
    let tint = [
        uniform(shader, GLASS_RESTING_TINT_UNIFORM),
        uniform(shader, GLASS_RESTING_TINT_UNIFORM + 1),
        uniform(shader, GLASS_RESTING_TINT_UNIFORM + 2),
        uniform(shader, GLASS_RESTING_TINT_UNIFORM + 3),
    ];
    (tint.iter().all(|channel| channel.is_finite()) && tint[3].to_bits() == ONE_BITS)
        .then_some(terminal)
}
