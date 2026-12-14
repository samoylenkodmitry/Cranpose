use std::hash::{Hash, Hasher};

use crate::{
    Brush, Color, ColorFilter, CornerRadii, DrawGroup, DrawPrimitive, FxHasher, GroupMarker,
    ImageBitmap, LayerShape, Point, Rect, RenderEffect, RuntimeShader, ShadowPrimitive, Stroke,
};

/// A hash of the data that decides how something renders, so a renderer can tell cheaply whether a
/// cached result is still valid.
pub trait RenderHash {
    /// Returns a hash over exactly the values that change what is drawn. Equal values give equal
    /// hashes.
    fn render_hash(&self) -> u64;
}

impl RenderHash for Color {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_color(*self, state))
    }
}

impl RenderHash for Point {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_point(*self, state))
    }
}

impl RenderHash for Rect {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_rect(*self, state))
    }
}

impl RenderHash for CornerRadii {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_corner_radii(*self, state))
    }
}

impl RenderHash for LayerShape {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_layer_shape(*self, state))
    }
}

impl RenderHash for Stroke {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_stroke(*self, state))
    }
}

impl RenderHash for Brush {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_brush(self, state))
    }
}

impl RenderHash for ColorFilter {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_color_filter(self, state))
    }
}

impl RenderHash for ImageBitmap {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| self.id().hash(state))
    }
}

impl RenderHash for RuntimeShader {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_runtime_shader(self, state))
    }
}

impl RenderHash for RenderEffect {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_render_effect(self, state))
    }
}

impl RenderHash for DrawPrimitive {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_draw_primitive(self, state))
    }
}

impl RenderHash for ShadowPrimitive {
    fn render_hash(&self) -> u64 {
        finish_hash(|state| hash_shadow_primitive(self, state))
    }
}

fn finish_hash(write: impl FnOnce(&mut FxHasher)) -> u64 {
    let mut hasher = FxHasher::default();
    write(&mut hasher);
    hasher.finish()
}

fn hash_f32_bits<H: Hasher>(value: f32, state: &mut H) {
    value.to_bits().hash(state);
}

fn hash_color<H: Hasher>(color: Color, state: &mut H) {
    hash_f32_bits(color.0, state);
    hash_f32_bits(color.1, state);
    hash_f32_bits(color.2, state);
    hash_f32_bits(color.3, state);
}

fn hash_point<H: Hasher>(point: Point, state: &mut H) {
    hash_f32_bits(point.x, state);
    hash_f32_bits(point.y, state);
}

fn hash_rect<H: Hasher>(rect: Rect, state: &mut H) {
    hash_f32_bits(rect.x, state);
    hash_f32_bits(rect.y, state);
    hash_f32_bits(rect.width, state);
    hash_f32_bits(rect.height, state);
}

fn hash_corner_radii<H: Hasher>(radii: CornerRadii, state: &mut H) {
    hash_f32_bits(radii.top_left, state);
    hash_f32_bits(radii.top_right, state);
    hash_f32_bits(radii.bottom_right, state);
    hash_f32_bits(radii.bottom_left, state);
}

/// Every stroke field feeds the hash: layer/scene-range surface caches key off
/// content hashes, so a width/cap/join change that did not move the hash would
/// replay a stale cached surface.
fn hash_stroke<H: Hasher>(stroke: Stroke, state: &mut H) {
    hash_f32_bits(stroke.width, state);
    stroke.cap.hash(state);
    stroke.join.hash(state);
}

fn hash_optional_stroke<H: Hasher>(stroke: Option<Stroke>, state: &mut H) {
    match stroke {
        Some(stroke) => {
            1u8.hash(state);
            hash_stroke(stroke, state);
        }
        None => 0u8.hash(state),
    }
}

fn hash_layer_shape<H: Hasher>(shape: LayerShape, state: &mut H) {
    match shape {
        LayerShape::Rectangle => 0u8.hash(state),
        LayerShape::Rounded(shape) => {
            1u8.hash(state);
            hash_corner_radii(shape.radii(), state);
        }
    }
}

pub(crate) fn hash_brush<H: Hasher>(brush: &Brush, state: &mut H) {
    match brush {
        Brush::Solid(color) => {
            0u8.hash(state);
            hash_color(*color, state);
        }
        Brush::LinearGradient {
            colors,
            stops,
            start,
            end,
            tile_mode,
        } => {
            1u8.hash(state);
            hash_color_slice(colors, state);
            hash_optional_stop_list(stops.as_deref(), state);
            hash_point(*start, state);
            hash_point(*end, state);
            tile_mode.hash(state);
        }
        Brush::RadialGradient {
            colors,
            stops,
            center,
            radius,
            tile_mode,
        } => {
            2u8.hash(state);
            hash_color_slice(colors, state);
            hash_optional_stop_list(stops.as_deref(), state);
            hash_point(*center, state);
            hash_f32_bits(*radius, state);
            tile_mode.hash(state);
        }
        Brush::SweepGradient {
            colors,
            stops,
            center,
        } => {
            3u8.hash(state);
            hash_color_slice(colors, state);
            hash_optional_stop_list(stops.as_deref(), state);
            hash_point(*center, state);
        }
    }
}

fn hash_color_slice<H: Hasher>(colors: &[Color], state: &mut H) {
    colors.len().hash(state);
    for color in colors {
        hash_color(*color, state);
    }
}

fn hash_optional_stop_list<H: Hasher>(stops: Option<&[f32]>, state: &mut H) {
    match stops {
        Some(stops) => {
            1u8.hash(state);
            stops.len().hash(state);
            for stop in stops {
                hash_f32_bits(*stop, state);
            }
        }
        None => 0u8.hash(state),
    }
}

fn hash_color_filter<H: Hasher>(filter: &ColorFilter, state: &mut H) {
    match filter {
        ColorFilter::Tint(color) => {
            0u8.hash(state);
            hash_color(*color, state);
        }
        ColorFilter::Modulate(color) => {
            1u8.hash(state);
            hash_color(*color, state);
        }
        ColorFilter::Matrix(matrix) => {
            2u8.hash(state);
            for &value in matrix.iter() {
                hash_f32_bits(value, state);
            }
        }
    }
}

fn hash_runtime_shader_program<H: Hasher>(shader: &RuntimeShader, state: &mut H) {
    shader.source_hash().hash(state);
    shader.overrides_hash().hash(state);
    shader.specialization_exact().hash(state);
    shader.batched_source().hash(state);
    shader.position_independent().hash(state);
    shader.preserves_transparency().hash(state);
    hash_f32_bits(shader.input_padding(), state);
    hash_f32_bits(shader.inward_input_padding(), state);
    hash_f32_bits(shader.device_input_padding(), state);
    hash_f32_bits(shader.output_padding(), state);
    for rect in [shader.output_support(), shader.sample_domain()] {
        match rect {
            Some(rect) => {
                1u8.hash(state);
                hash_f32_bits(rect.x, state);
                hash_f32_bits(rect.y, state);
                hash_f32_bits(rect.width, state);
                hash_f32_bits(rect.height, state);
            }
            None => 0u8.hash(state),
        }
    }
    shader.hash_substrates(state);
    if let Some(large) = shader
        .specialization
        .as_deref()
        .and_then(|spec| spec.large_draws.as_ref())
    {
        1u8.hash(state);
        large.min_pixels.hash(state);
        large.specialization.overrides.len().hash(state);
        for (name, value) in &large.specialization.overrides {
            name.hash(state);
            value.to_bits().hash(state);
        }
        large.specialization.exact.hash(state);
    } else {
        0u8.hash(state);
    }
}

fn hash_runtime_shader_parameters<H: Hasher>(shader: &RuntimeShader, state: &mut H) {
    shader.uniforms().len().hash(state);
    for uniform in shader.uniforms() {
        hash_f32_bits(*uniform, state);
    }
}

fn hash_runtime_shader<H: Hasher>(shader: &RuntimeShader, state: &mut H) {
    hash_runtime_shader_program(shader, state);
    hash_runtime_shader_parameters(shader, state);
}

fn hash_render_effect_program<H: Hasher>(effect: &RenderEffect, state: &mut H) {
    match effect {
        RenderEffect::Blur {
            radius_x,
            radius_y,
            edge_treatment,
        } => {
            0u8.hash(state);
            hash_f32_bits(*radius_x, state);
            hash_f32_bits(*radius_y, state);
            edge_treatment.hash(state);
        }
        RenderEffect::Offset { offset_x, offset_y } => {
            1u8.hash(state);
            hash_f32_bits(*offset_x, state);
            hash_f32_bits(*offset_y, state);
        }
        RenderEffect::Shader { shader } => {
            2u8.hash(state);
            hash_runtime_shader_program(shader, state);
        }
        RenderEffect::Chain { first, second } => {
            3u8.hash(state);
            hash_render_effect_program(first, state);
            hash_render_effect_program(second, state);
        }
    }
}

fn hash_render_effect_parameters<H: Hasher>(effect: &RenderEffect, state: &mut H) {
    match effect {
        RenderEffect::Blur { .. } => 0u8.hash(state),
        RenderEffect::Offset { .. } => 1u8.hash(state),
        RenderEffect::Shader { shader } => {
            2u8.hash(state);
            hash_runtime_shader_parameters(shader, state);
        }
        RenderEffect::Chain { first, second } => {
            3u8.hash(state);
            hash_render_effect_parameters(first, state);
            hash_render_effect_parameters(second, state);
        }
    }
}

fn hash_render_effect<H: Hasher>(effect: &RenderEffect, state: &mut H) {
    hash_render_effect_program(effect, state);
    hash_render_effect_parameters(effect, state);
}

fn same_overrides(a: &[(&'static str, f64)], b: &[(&'static str, f64)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(lhs, rhs)| lhs.0 == rhs.0 && lhs.1.to_bits() == rhs.1.to_bits())
}

fn same_substrates(a: &[crate::SubstrateSpec], b: &[crate::SubstrateSpec]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(lhs, rhs)| lhs.same_bits(rhs))
}

fn same_large_draws(
    left: Option<&crate::render_effect::LargeDrawSpecialization>,
    right: Option<&crate::render_effect::LargeDrawSpecialization>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(la), Some(lb)) => {
            la.min_pixels == lb.min_pixels
                && same_specialization(Some(&la.specialization), Some(&lb.specialization))
        }
        _ => false,
    }
}

fn same_specialization(
    left: Option<&crate::render_effect::ShaderSpecialization>,
    right: Option<&crate::render_effect::ShaderSpecialization>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            same_overrides(&a.overrides, &b.overrides)
                && a.exact == b.exact
                && same_substrates(&a.substrates, &b.substrates)
                && same_large_draws(a.large_draws.as_ref(), b.large_draws.as_ref())
        }
        (Some(spec), None) | (None, Some(spec)) => {
            spec.overrides.is_empty()
                && !spec.exact
                && spec.substrates.is_empty()
                && spec.large_draws.is_none()
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "render_effect.rs is at its line budget"
)]
impl RuntimeShader {
    /// Hash of this shader's program identity (source, pipeline overrides,
    /// substrates, padding, domains, and execution flags), excluding mutable
    /// uniform parameters.
    pub fn program_hash(&self) -> u64 {
        finish_hash(|state| hash_runtime_shader_program(self, state))
    }

    /// Hash of this shader's mutable uniform parameter bytes.
    pub fn parameters_hash(&self) -> u64 {
        finish_hash(|state| hash_runtime_shader_parameters(self, state))
    }

    /// Returns `true` when `self` and `other` share the same shader program,
    /// binding/substrate layout, specialization, padding, and compositing
    /// flags, differing at most in uniform parameters.
    pub fn same_program(&self, other: &Self) -> bool {
        self.source_hash == other.source_hash
            && (std::sync::Arc::ptr_eq(&self.source, &other.source)
                || self.source.as_ref() == other.source.as_ref())
            && same_specialization(
                self.specialization.as_deref(),
                other.specialization.as_deref(),
            )
            && self.padding.same_bits(other.padding)
            && self.output_padding.to_bits() == other.output_padding.to_bits()
            && self.batched_source == other.batched_source
            && self.position_independent == other.position_independent
            && self.preserves_transparency == other.preserves_transparency
            && self.domains == other.domains
            && self.placeholder == other.placeholder
            && match (&self.precompiled, &other.precompiled) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    std::sync::Arc::ptr_eq(a, b) || a.library_hash == b.library_hash
                }
                _ => false,
            }
    }

    /// Returns `true` when `self` and `other` hold bit-identical uniform
    /// parameters.
    pub fn same_parameters(&self, other: &Self) -> bool {
        let left = self.uniforms.as_slice();
        let right = other.uniforms.as_slice();
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(a, b)| a.to_bits() == b.to_bits())
    }

    /// Copies uniform parameters from `other` into `self` when both share the
    /// same program, returning `true` on match.
    pub fn copy_parameters_from(&mut self, other: &Self) -> bool {
        if !self.same_program(other) {
            return false;
        }
        self.uniforms = other.uniforms.clone();
        true
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "render_effect.rs is at its line budget"
)]
impl RenderEffect {
    /// Hash of this effect's program and structural layout, excluding mutable
    /// shader uniform parameters.
    pub fn program_hash(&self) -> u64 {
        finish_hash(|state| hash_render_effect_program(self, state))
    }

    /// Hash of this effect's mutable shader uniform parameters.
    pub fn parameters_hash(&self) -> u64 {
        finish_hash(|state| hash_render_effect_parameters(self, state))
    }

    /// Returns `true` when `self` and `other` share the same effect structure,
    /// shader programs, padding, and binding layouts, differing at most in
    /// shader uniform parameters.
    pub fn same_program(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Blur {
                    radius_x: lx,
                    radius_y: ly,
                    edge_treatment: le,
                },
                Self::Blur {
                    radius_x: rx,
                    radius_y: ry,
                    edge_treatment: re,
                },
            ) => lx.to_bits() == rx.to_bits() && ly.to_bits() == ry.to_bits() && le == re,
            (
                Self::Offset {
                    offset_x: lx,
                    offset_y: ly,
                },
                Self::Offset {
                    offset_x: rx,
                    offset_y: ry,
                },
            ) => lx.to_bits() == rx.to_bits() && ly.to_bits() == ry.to_bits(),
            (Self::Shader { shader: left }, Self::Shader { shader: right }) => {
                std::sync::Arc::ptr_eq(left, right) || left.same_program(right)
            }
            (
                Self::Chain {
                    first: lf,
                    second: ls,
                },
                Self::Chain {
                    first: rf,
                    second: rs,
                },
            ) => lf.same_program(rf) && ls.same_program(rs),
            _ => false,
        }
    }

    /// Returns `true` when `self` and `other` carry bit-identical shader
    /// uniform parameters.
    pub fn same_parameters(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Blur { .. }, Self::Blur { .. }) | (Self::Offset { .. }, Self::Offset { .. }) => {
                true
            }
            (Self::Shader { shader: left }, Self::Shader { shader: right }) => {
                std::sync::Arc::ptr_eq(left, right) || left.same_parameters(right)
            }
            (
                Self::Chain {
                    first: lf,
                    second: ls,
                },
                Self::Chain {
                    first: rf,
                    second: rs,
                },
            ) => lf.same_parameters(rf) && ls.same_parameters(rs),
            _ => false,
        }
    }

    /// Copies shader uniform parameters from `other` into `self` in place when
    /// both share the same program, returning `true` on match.
    pub fn copy_parameters_from(&mut self, other: &Self) -> bool {
        if !self.same_program(other) {
            return false;
        }
        copy_effect_parameters_unchecked(self, other);
        true
    }
}

fn copy_effect_parameters_unchecked(target: &mut RenderEffect, source: &RenderEffect) {
    match (target, source) {
        (RenderEffect::Shader { shader: dst }, RenderEffect::Shader { shader: src }) => {
            if std::sync::Arc::ptr_eq(dst, src) || dst.same_parameters(src) {
                return;
            }
            std::sync::Arc::make_mut(dst).uniforms = src.uniforms.clone();
        }
        (
            RenderEffect::Chain {
                first: df,
                second: ds,
            },
            RenderEffect::Chain {
                first: sf,
                second: ss,
            },
        ) => {
            if !std::sync::Arc::ptr_eq(df, sf) && !df.same_parameters(sf) {
                copy_effect_parameters_unchecked(std::sync::Arc::make_mut(df), sf);
            }
            if !std::sync::Arc::ptr_eq(ds, ss) && !ds.same_parameters(ss) {
                copy_effect_parameters_unchecked(std::sync::Arc::make_mut(ds), ss);
            }
        }
        _ => {}
    }
}

fn hash_draw_primitive<H: Hasher>(primitive: &DrawPrimitive, state: &mut H) {
    match primitive {
        DrawPrimitive::Content => {
            0u8.hash(state);
        }
        DrawPrimitive::Blend {
            primitive,
            blend_mode,
        } => {
            1u8.hash(state);
            blend_mode.hash(state);
            hash_draw_primitive(primitive, state);
        }
        DrawPrimitive::Rect {
            rect,
            brush,
            stroke,
        } => {
            2u8.hash(state);
            hash_rect(*rect, state);
            hash_brush(brush, state);
            hash_optional_stroke(*stroke, state);
        }
        DrawPrimitive::RoundRect {
            rect,
            brush,
            radii,
            stroke,
        } => {
            3u8.hash(state);
            hash_rect(*rect, state);
            hash_brush(brush, state);
            hash_corner_radii(*radii, state);
            hash_optional_stroke(*stroke, state);
        }
        DrawPrimitive::Arc {
            rect,
            brush,
            center,
            radius,
            start_angle,
            sweep_angle,
            stroke,
            inner_radius,
        } => {
            6u8.hash(state);
            hash_rect(*rect, state);
            hash_brush(brush, state);
            hash_point(*center, state);
            hash_f32_bits(*radius, state);
            hash_f32_bits(*start_angle, state);
            hash_f32_bits(*sweep_angle, state);
            hash_optional_stroke(*stroke, state);
            hash_f32_bits(*inner_radius, state);
        }
        DrawPrimitive::Line {
            rect,
            brush,
            start,
            end,
            stroke,
        } => {
            9u8.hash(state);
            hash_rect(*rect, state);
            hash_brush(brush, state);
            hash_point(*start, state);
            hash_point(*end, state);
            hash_optional_stroke(Some(*stroke), state);
        }
        DrawPrimitive::Trapezoid {
            rect,
            brush,
            trapezoid,
        } => {
            10u8.hash(state);
            hash_rect(*rect, state);
            hash_brush(brush, state);
            for value in [trapezoid.left, trapezoid.right]
                .into_iter()
                .chain(trapezoid.top)
                .chain(trapezoid.bottom)
            {
                hash_f32_bits(value, state);
            }
            [trapezoid.open_left, trapezoid.open_right].hash(state);
        }
        DrawPrimitive::Image {
            rect,
            image,
            alpha,
            color_filter,
            sampling,
            src_rect,
        } => {
            4u8.hash(state);
            hash_rect(*rect, state);
            image.id().hash(state);
            hash_f32_bits(*alpha, state);
            sampling.hash(state);
            match color_filter {
                Some(filter) => {
                    1u8.hash(state);
                    hash_color_filter(filter, state);
                }
                None => 0u8.hash(state),
            }
            match src_rect {
                Some(rect) => {
                    1u8.hash(state);
                    hash_rect(*rect, state);
                }
                None => 0u8.hash(state),
            }
        }
        DrawPrimitive::Text(text) => {
            7u8.hash(state);
            hash_rect(text.rect, state);
            text.text.hash(state);
            hash_text_style(&text.style, state);
            hash_brush(&text.brush, state);
        }
        DrawPrimitive::Shadow(shadow) => {
            5u8.hash(state);
            hash_shadow_primitive(shadow, state);
        }
        DrawPrimitive::Group(GroupMarker::Start(group)) => {
            11u8.hash(state);
            hash_draw_group(group, state);
        }
        DrawPrimitive::Group(GroupMarker::End) => {
            12u8.hash(state);
        }
    }
}

/// Hashes every value of `group` that changes where its draws land.
pub(crate) fn hash_draw_group<H: Hasher>(group: &DrawGroup, state: &mut H) {
    hash_point(group.translation, state);
    hash_f32_bits(group.scale_x, state);
    hash_f32_bits(group.scale_y, state);
    hash_f32_bits(group.rotation, state);
    hash_rect(group.bounds, state);
    group.clip.hash(state);
    group.isolated.hash(state);
}

fn hash_text_style<H: Hasher>(style: &crate::DrawTextStyle, state: &mut H) {
    style.font_family.hash(state);
    hash_f32_bits(style.font_size, state);
    style.font_weight.hash(state);
    style.font_style.hash(state);
    hash_f32_bits(style.letter_spacing, state);
    match style.line_height {
        Some(line_height) => {
            1u8.hash(state);
            hash_f32_bits(line_height, state);
        }
        None => 0u8.hash(state),
    }
    style.align.hash(state);
    style.vertical_align.hash(state);
}

fn hash_shadow_primitive<H: Hasher>(shadow: &ShadowPrimitive, state: &mut H) {
    match shadow {
        ShadowPrimitive::Drop {
            shape,
            cutout,
            blur_radius,
            blend_mode,
        } => {
            0u8.hash(state);
            hash_draw_primitive(shape, state);
            match cutout {
                Some(cutout) => {
                    1u8.hash(state);
                    hash_draw_primitive(cutout, state);
                }
                None => 0u8.hash(state),
            }
            hash_f32_bits(*blur_radius, state);
            blend_mode.hash(state);
        }
        ShadowPrimitive::Inner {
            fill,
            cutout,
            blur_radius,
            blend_mode,
            clip_rect,
        } => {
            1u8.hash(state);
            hash_draw_primitive(fill, state);
            hash_draw_primitive(cutout, state);
            hash_f32_bits(*blur_radius, state);
            blend_mode.hash(state);
            hash_rect(*clip_rect, state);
        }
    }
}

#[cfg(test)]
#[path = "tests/render_hash_tests.rs"]
mod tests;
