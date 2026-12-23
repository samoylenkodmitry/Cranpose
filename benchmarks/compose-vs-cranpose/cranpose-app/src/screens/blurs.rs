use std::sync::{Arc, OnceLock};

use cranpose::prelude::*;
use cranpose_ui::RuntimeShader;

use super::{
    rememberFrameSeconds,
    shadows::{AnimatedCardGrid, CardEffect},
};
use crate::data::PALETTE;

const BLUR_TINT_WGSL: &str = concat!(
    include_str!("../../../../../crates/cranpose-ui-graphics/shaders/runtime_shader_prelude.wgsl"),
    "
@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(input_texture));
    let region = u[59u];
    var uv = input.uv;
    if (region.z > 0.0 && region.w > 0.0) {
        let half_px = vec2<f32>(0.5) / region.zw;
        let clamped = clamp(input.uv, half_px, vec2<f32>(1.0) - half_px);
        uv = (region.xy + clamped * region.zw) / dims;
    }
    let src = textureSampleLevel(input_texture, input_sampler, uv, 0.0);
    return vec4<f32>(src.g * 0.85, src.r * 0.9, src.b, src.a) * u[63u].z;
}
",
);

fn blur_tint_shader() -> RuntimeShader {
    static SOURCE: OnceLock<Arc<str>> = OnceLock::new();
    let source = SOURCE.get_or_init(|| Arc::from(BLUR_TINT_WGSL));
    let mut shader = RuntimeShader::from_shared_source(Arc::clone(source));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    shader
}

/// `columns × rows` cards fill the screen, each wrapped in a foreground blur
/// whose radius tracks the frame clock inside the graphics-layer block so
/// every frame misses the blur cache without recomposing.
#[composable]
pub fn BlursScreen(columns: usize, rows: usize) {
    AnimatedCardGrid(columns, rows, CardEffect::Blur);
}

/// `columns × rows` cards fill the screen with a foreground blur chained into
/// a runtime tint shader so every frame exercises both blur and shader atlas
/// batching.
#[composable]
pub fn BlurShaderScreen(columns: usize, rows: usize) {
    AnimatedCardGrid(columns, rows, CardEffect::BlurShader);
}

/// `columns × rows` static backdrop-blurred cards sit over colour bands under
/// a translucent overlay whose alpha follows the frame clock so every frame
/// visits backdrop stage planning with cache hits.
#[composable]
pub fn BackdropHitScreen(columns: usize, rows: usize) {
    BackdropGrid(columns, rows, CardEffect::BackdropHit);
}

/// `columns × rows` backdrop-blurred cards over static colour bands move their
/// blur radius inside the graphics-layer block so every frame misses the
/// backdrop cache.
#[composable]
pub fn BackdropMissScreen(columns: usize, rows: usize) {
    BackdropGrid(columns, rows, CardEffect::BackdropMiss);
}

#[composable]
fn BackdropGrid(columns: usize, rows: usize, effect: CardEffect) {
    let animate_overlay = effect == CardEffect::BackdropHit;
    let seconds = rememberFrameSeconds();
    Box(
        Modifier::empty().fill_max_width().weight(1.0),
        BoxSpec::default(),
        move || {
            Row(Modifier::empty().fill_max_size(), RowSpec::new(), || {
                for stripe in 0..8 {
                    Box(
                        Modifier::empty()
                            .weight(1.0)
                            .fill_max_height()
                            .background(PALETTE[stripe % PALETTE.len()]),
                        BoxSpec::default(),
                        || {},
                    );
                }
            });
            Column(
                Modifier::empty().fill_max_size(),
                ColumnSpec::new(),
                move || {
                    AnimatedCardGrid(columns, rows, effect);
                },
            );
            if animate_overlay {
                // Sit above the backdrop cards so full-viewport damage triggers
                // stage resolution each frame with unchanged content beneath.
                Box(
                    Modifier::empty()
                        .fill_max_size()
                        .graphics_layer_block(move |layer| {
                            layer.alpha = 0.02 + 0.01 * (seconds.get() * 2.0).sin();
                        })
                        .background(Color(0.0, 0.0, 0.0, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

pub(super) fn apply_blur(
    modifier: Modifier,
    phase: f32,
    seconds: MutableState<f32>,
    shape: RoundedCornerShape,
) -> Modifier {
    // Read inside the graphics-layer block so each frame misses the
    // foreground blur cache without recomposing the subtree.
    modifier.graphics_layer_block(move |layer| {
        let t = seconds.get();
        let radius = 6.0 + 2.0 * (t * 2.0 + phase).sin();
        layer.render_effect = Some(RenderEffect::blur(radius));
        layer.clip = true;
        layer.shape = LayerShape::Rounded(shape);
    })
}

pub(super) fn apply_blur_shader(
    modifier: Modifier,
    phase: f32,
    seconds: MutableState<f32>,
    shape: RoundedCornerShape,
) -> Modifier {
    let shader = blur_tint_shader();
    // A small rotation clears `grid_dest` so the batched shader tail runs in
    // `run_foreground_shader_batches` for shared atlas encoding.
    modifier.graphics_layer_block(move |layer| {
        let t = seconds.get();
        let radius = 6.0 + 2.0 * (t * 2.0 + phase).sin();
        layer.render_effect =
            Some(RenderEffect::blur(radius).then(RenderEffect::runtime_shader(shader.clone())));
        layer.clip = true;
        layer.shape = LayerShape::Rounded(shape);
        layer.rotation_z = 0.5;
    })
}

pub(super) fn apply_backdrop_hit(modifier: Modifier, shape: RoundedCornerShape) -> Modifier {
    modifier.graphics_layer_block(move |layer| {
        layer.backdrop_effect = Some(RenderEffect::blur(6.0));
        layer.clip = true;
        layer.shape = LayerShape::Rounded(shape);
    })
}

pub(super) fn apply_backdrop_miss(
    modifier: Modifier,
    phase: f32,
    seconds: MutableState<f32>,
    shape: RoundedCornerShape,
) -> Modifier {
    modifier.graphics_layer_block(move |layer| {
        let t = seconds.get();
        let radius = 6.0 + 2.0 * (t * 2.0 + phase).sin();
        layer.backdrop_effect = Some(RenderEffect::blur(radius));
        layer.clip = true;
        layer.shape = LayerShape::Rounded(shape);
    })
}
