use cranpose::prelude::*;
use cranpose_ui::text::{SpanStyle, TextUnit};
use cranpose_ui_graphics::{
    Color, CompositingStrategy, Dp, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, RenderEffect,
    RuntimeShader, ShaderPlaceholder,
};

pub const DEFAULT_LAYERS: usize = 64;
pub const DEFAULT_SHADER_VARIANTS: usize = 16;
pub const GPU_LOGICAL_WIDTH: u32 = 400;
pub const GPU_LOGICAL_HEIGHT: u32 = 440;
pub const WATCH_LOGICAL_WIDTH: u32 = 198;
pub const WATCH_LOGICAL_HEIGHT: u32 = 242;
pub const DEFAULT_DENSITY_SCALE: u32 = 2;
pub const DEFAULT_DENSITY: f32 = DEFAULT_DENSITY_SCALE as f32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectLayersSpec {
    pub layers: usize,
    pub shader_variants: usize,
}

impl Default for EffectLayersSpec {
    fn default() -> Self {
        Self {
            layers: DEFAULT_LAYERS,
            shader_variants: DEFAULT_SHADER_VARIANTS,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct LayerCounts {
    procedural_keys: usize,
    sampled_keys: usize,
    blur_cards: usize,
    nested_pairs: usize,
    backdrop_strips: usize,
    procedural_variants: usize,
    sampled_variants: usize,
}

impl LayerCounts {
    fn from_spec(spec: EffectLayersSpec) -> Self {
        let total = spec.layers.max(8);
        let backdrop_strips = (total / 16).clamp(2, 4);
        let remaining = total.saturating_sub(backdrop_strips);
        let procedural_keys = remaining / 4;
        let sampled_keys = remaining / 4;
        let blur_cards = remaining / 4;
        let leftover = remaining.saturating_sub(procedural_keys + sampled_keys + blur_cards);
        let nested_pairs = (leftover / 2).max(1);
        let extra = leftover.saturating_sub(nested_pairs * 2);
        let variants = spec.shader_variants.max(2);
        let procedural_variants = (variants / 2).max(1);
        let sampled_variants = variants.saturating_sub(procedural_variants).max(1);
        Self {
            procedural_keys: procedural_keys + extra,
            sampled_keys,
            blur_cards,
            nested_pairs,
            backdrop_strips,
            procedural_variants,
            sampled_variants,
        }
    }
}

fn procedural_key_shader(index: usize, variant: usize) -> RuntimeShader {
    // Distinct numeric constants per variant force distinct WGSL modules and pipelines.
    let v = variant as f32;
    let r_gain = 0.55 + (v * 0.041) % 0.40;
    let g_gain = 0.45 + (v * 0.067) % 0.45;
    let b_gain = 0.62 + (v * 0.053) % 0.35;
    let rim_width = 0.08 + (v * 0.007) % 0.08;
    let source = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
    let edge = min(min(input.uv.x, 1.0 - input.uv.x), min(input.uv.y, 1.0 - input.uv.y));
    let rim = select(0.28, 0.96, edge > {rim_width:.4});
    let gain = vec3<f32>({r_gain:.4}, {g_gain:.4}, {b_gain:.4});
    let glow = 0.72 + 0.28 * (1.0 - input.uv.y);
    return vec4<f32>(u[0u].rgb * gain * rim * glow, 1.0);
}}"
    );
    let mut shader = RuntimeShader::new(&source);
    let idx = index as f32;
    shader.set_float4(
        0,
        0.35 + ((idx * 0.13) % 0.60),
        0.30 + ((idx * 0.19) % 0.60),
        0.45 + ((idx * 0.11) % 0.50),
        1.0,
    );
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color::from_rgb_u8(54, 62, 82),
        shape: None,
    }));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    shader
}

fn sampled_key_shader(index: usize, variant: usize) -> RuntimeShader {
    let v = variant as f32;
    let mix_r = 0.68 + (v * 0.037) % 0.30;
    let mix_g = 0.60 + (v * 0.059) % 0.35;
    let mix_b = 0.74 + (v * 0.043) % 0.24;
    let lift = 0.03 + (v * 0.009) % 0.07;
    let source = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
    let atlas_size = vec2<f32>(textureDimensions(input_texture));
    let rect = u[59u];
    let has_rect = rect.z > 0.0 && rect.w > 0.0;
    let safe_size = max(rect.zw, vec2<f32>(1.0));
    let inset = vec2<f32>(0.5) / safe_size;
    let mapped = (rect.xy + clamp(input.uv, inset, vec2<f32>(1.0) - inset) * rect.zw) / atlas_size;
    let src = textureSampleLevel(input_texture, input_sampler, select(input.uv, mapped, has_rect), 0.0);
    let tint = vec3<f32>({mix_r:.4}, {mix_g:.4}, {mix_b:.4}) * u[0u].rgb;
    let rgb = clamp(src.rgb * tint + vec3<f32>({lift:.4}), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb, src.a) * u[63u].z;
}}"
    );
    let mut shader = RuntimeShader::new(&source);
    let idx = index as f32;
    shader.set_float4(
        0,
        0.70 + ((idx * 0.07) % 0.28),
        0.65 + ((idx * 0.11) % 0.30),
        0.72 + ((idx * 0.09) % 0.25),
        1.0,
    );
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color::from_rgb_u8(62, 74, 96),
        shape: None,
    }));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    shader
}

fn label_style() -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(9.0),
            color: Some(Color::from_rgb_u8(242, 245, 250)),
            ..SpanStyle::default()
        },
        ..TextStyle::default()
    }
}

fn palette_color(index: usize) -> Color {
    let r = u8::try_from(64 + ((index * 37) % 150)).unwrap_or(120);
    let g = u8::try_from(72 + ((index * 53) % 140)).unwrap_or(130);
    let b = u8::try_from(96 + ((index * 29) % 135)).unwrap_or(160);
    Color::from_rgb_u8(r, g, b)
}

#[composable]
fn BackdropBand(start_index: usize, count: usize) {
    Box(
        Modifier::empty()
            .fill_max_width()
            .weight(0.55)
            .clip_to_bounds(),
        BoxSpec::default(),
        move || {
            Row(
                Modifier::empty().fill_max_size(),
                RowSpec::default(),
                move || {
                    for stripe in 0..8usize {
                        Box(
                            Modifier::empty()
                                .weight(1.0)
                                .fill_max_height()
                                .background(palette_color(start_index * 7 + stripe * 3)),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
            Row(
                Modifier::empty().fill_max_size().padding(4.0),
                RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(4.0)),
                move || {
                    for offset in 0..count {
                        let id = start_index + offset;
                        Box(
                            Modifier::empty()
                                .weight(1.0)
                                .fill_max_height()
                                .rounded_corners(6.0)
                                .backdrop_blur(Dp(6.0))
                                .background(Color::from_rgba_u8(255, 255, 255, 36)),
                            BoxSpec::new().content_alignment(Alignment::CENTER),
                            move || {
                                Text(format!("G{id:02}"), Modifier::empty(), label_style());
                            },
                        );
                    }
                },
            );
        },
    );
}

#[composable]
fn CardGrid(count: usize, weight: f32, cell: impl Fn(usize) + Copy + 'static) {
    let cols = 8usize.min(count.max(1));
    let rows = count.div_ceil(cols);
    Column(
        Modifier::empty().fill_max_width().weight(weight),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(3.0)),
        move || {
            for row in 0..rows {
                Row(
                    Modifier::empty().fill_max_width().weight(1.0),
                    RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(3.0)),
                    move || {
                        for col in 0..cols {
                            let idx = row * cols + col;
                            if idx < count {
                                cell(idx);
                            } else {
                                Spacer(Modifier::empty().weight(1.0).fill_max_height());
                            }
                        }
                    },
                );
            }
        },
    );
}

#[composable]
fn ProceduralKeyGrid(count: usize, variants: usize) {
    CardGrid(count, 1.4, move |idx| {
        let layer = GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(procedural_key_shader(
                idx,
                idx % variants,
            ))),
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        };
        Box(
            Modifier::empty()
                .weight(1.0)
                .fill_max_height()
                .rounded_corners(5.0)
                .graphics_layer_value(layer),
            BoxSpec::new().content_alignment(Alignment::CENTER),
            || {},
        );
    });
}

#[composable]
fn OffscreenEffectCard(effect: RenderEffect, background: Color, content: impl Fn() + 'static) {
    let layer = GraphicsLayer {
        render_effect: Some(effect),
        compositing_strategy: CompositingStrategy::Offscreen,
        ..GraphicsLayer::default()
    };
    Box(
        Modifier::empty()
            .weight(1.0)
            .fill_max_height()
            .graphics_layer_value(layer)
            .rounded_corners(5.0)
            .background(background),
        BoxSpec::new().content_alignment(Alignment::CENTER),
        content,
    );
}

#[composable]
fn SampledKeyGrid(count: usize, variants: usize) {
    CardGrid(count, 1.4, move |idx| {
        OffscreenEffectCard(
            RenderEffect::runtime_shader(sampled_key_shader(idx, idx % variants)),
            palette_color(idx + 11),
            move || {
                Text(format!("S{idx:02}"), Modifier::empty(), label_style());
            },
        );
    });
}

#[composable]
fn BlurCardGrid(count: usize) {
    CardGrid(count, 1.2, move |idx| {
        OffscreenEffectCard(
            RenderEffect::blur(4.0),
            palette_color(idx + 29),
            move || {
                Box(
                    Modifier::empty()
                        .size_points(12.0, 10.0)
                        .rounded_corners(2.0)
                        .background(Color::from_rgb_u8(245, 224, 118)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
}

#[composable]
fn NestedLayerRow(pairs: usize) {
    Row(
        Modifier::empty().fill_max_width().weight(0.9),
        RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(3.0)),
        move || {
            for idx in 0..pairs {
                let outer = GraphicsLayer {
                    alpha: 0.88,
                    compositing_strategy: CompositingStrategy::Offscreen,
                    ..GraphicsLayer::default()
                };
                Box(
                    Modifier::empty()
                        .weight(1.0)
                        .fill_max_height()
                        .graphics_layer_value(outer)
                        .rounded_corners(6.0)
                        .background(palette_color(idx + 47))
                        .padding(3.0),
                    BoxSpec::new().content_alignment(Alignment::CENTER),
                    move || {
                        let inner = GraphicsLayer {
                            alpha: 0.82,
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..GraphicsLayer::default()
                        };
                        Box(
                            Modifier::empty()
                                .fill_max_size()
                                .graphics_layer_value(inner)
                                .rounded_corners(4.0)
                                .background(palette_color(idx + 5)),
                            BoxSpec::new().content_alignment(Alignment::CENTER),
                            move || {
                                Text(format!("N{idx:02}"), Modifier::empty(), label_style());
                            },
                        );
                    },
                );
            }
        },
    );
}

#[composable]
pub fn EffectLayersScreen(spec: EffectLayersSpec) {
    let counts = LayerCounts::from_spec(spec);
    let top_strips = counts.backdrop_strips / 2;
    let bottom_strips = counts.backdrop_strips.saturating_sub(top_strips);
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color::from_rgb_u8(18, 22, 30))
            .padding(4.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(4.0)),
        move || {
            BackdropBand(0, top_strips);
            ProceduralKeyGrid(counts.procedural_keys, counts.procedural_variants);
            SampledKeyGrid(counts.sampled_keys, counts.sampled_variants);
            BlurCardGrid(counts.blur_cards);
            NestedLayerRow(counts.nested_pairs);
            if bottom_strips > 0 {
                BackdropBand(top_strips, bottom_strips);
            }
        },
    );
}
