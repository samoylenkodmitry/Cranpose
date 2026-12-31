// Splits large liquid-glass draws into a flat interior scissor shaded by a
// minimal face-tone fragment program and up to four edge strips shaded by the
// full runtime shader.

use cranpose_ui_graphics::{
    GLASS_DROP_UNIFORM, GLASS_INNER_RIM_UNIFORM, GLASS_OPTICAL_PROJECTION_UNIFORM,
    GLASS_PANE_BLEND_UNIFORM, GLASS_RIPPLE_UNIFORM, LIQUID_GLASS_SPECIALIZATIONS, RuntimeShader,
    is_liquid_glass_shader, liquid_glass_flags,
};

use super::{BlurPipelines, ShaderEntry, fullscreen_pipeline_job};
use crate::{
    fixed_pipeline::{FixedPipeline, FixedPipelineJob},
    pipeline_compiler::PipelineCompiler,
    pipeline_recorder::PipelineRecorder,
    render::{FULLSCREEN_VS, TargetRect},
    scissor::intersect_target_rects,
    shader_cache::shader_specialization_enabled,
    shaders,
    shared_shader::SharedShader,
};

// Below this area in target pixels, keeping one draw beats switching pipelines
// across up to four scissor strips.
pub(super) const MIN_INTERIOR_PIXELS: u64 = 16_384;

const GRADIENT_EXTENT_DP: f32 = 1.333_333_4;
const EDGE_EXTENT_DP: f32 = 0.333_333_34;
const MIN_BAND_WIDTH_PX: f32 = 1.0;
const MIN_LINE_WIDTH_PX: f32 = 1.4;
const ONE_BITS: u32 = 1.0_f32.to_bits();
const TWO_BITS: u32 = 2.0_f32.to_bits();
const THREE_BITS: u32 = 3.0_f32.to_bits();
const CORNER_PULL: f32 = 1.0 - std::f32::consts::FRAC_1_SQRT_2;
// How far an amplitude of one moves the outline inwards at most: the three
// lobes of a wobble at their peak, and a bulge less its mean.
const WOBBLE_PULL: f32 = 0.5 * (1.0 + 0.6 + 0.35);
const BULGE_PULL: f32 = 1.0 - 0.212_206_6;
// How deep the light of the inner rim reaches, in depths of its line, as in the shader.
const INNER_RIM_REACH: f32 = 3.2;

const REQUIRED_INACTIVE_FLAGS: &[&str] = &[
    "GLASS_LOUPE_OFF",
    "GLASS_FOLD_OFF",
    "GLASS_SCENE_SHAPES_OFF",
    "GLASS_STRAIN_OFF",
    "GLASS_TOUCH_OFF",
    "GLASS_CONTENT_MASK_OFF",
    "GLASS_OPTICAL_BLUR_OFF",
    "GLASS_RING_SHADOW_OFF",
    "GLASS_ZOOM_OFF",
    "GLASS_ADAPTIVE_FROST_OFF",
    "GLASS_INK_OFF",
    "GLASS_SEPARATE_CONTENT_OFF",
    "GLASS_INSET_SHADOW_OFF",
    "GLASS_PARTIAL_ACTIVITY_OFF",
    "GLASS_CAPSULE_SMOOTHING_OFF",
    "GLASS_TAIL_OFF",
    "GLASS_TINT_TRANSMISSION_OFF",
];

const REQUIRED_INACTIVE_MASK: u64 = liquid_glass_flags(REQUIRED_INACTIVE_FLAGS);

// Whether the glass mixes a second blur of the content into its image.
#[derive(Clone, Copy)]
enum GlassInterior {
    Plain,
    Pane,
}

impl GlassInterior {
    const ALL: [Self; 2] = [Self::Plain, Self::Pane];

    fn of(padded: &[f32; RuntimeShader::MAX_UNIFORMS]) -> Self {
        if padded[GLASS_PANE_BLEND_UNIFORM] > 0.0 {
            Self::Pane
        } else {
            Self::Plain
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Plain => "effect/liquid-glass-interior",
            Self::Pane => "effect/liquid-glass-interior-pane",
        }
    }
}

pub(super) struct GlassInteriorPipeline {
    shader: SharedShader,
    pipelines: [FixedPipeline; GlassInterior::ALL.len()],
    compiler: PipelineCompiler,
    pipeline_cache: Option<wgpu::PipelineCache>,
    recorder: PipelineRecorder,
    surface_format: wgpu::TextureFormat,
    adapter_backend: wgpu::Backend,
}

impl GlassInteriorPipeline {
    pub(super) fn new(
        device: &wgpu::Device,
        layouts: [Option<&wgpu::BindGroupLayout>; 2],
        blurs: &BlurPipelines,
        pipeline_cache: &crate::shader_cache::PipelineCacheTarget,
    ) -> Self {
        let shader = SharedShader::new(
            device,
            blurs.adapter_backend,
            "Liquid Glass Interior Shader",
            shaders::LIQUID_GLASS_INTERIOR,
            &layouts,
        );
        Self {
            shader,
            pipelines: GlassInterior::ALL.map(|interior| {
                pipeline_cache.fixed_pipeline(blurs.surface_format, interior.label())
            }),
            compiler: blurs.compiler.clone(),
            pipeline_cache: blurs.pipeline_cache.clone(),
            recorder: blurs.recorder.clone(),
            surface_format: blurs.surface_format,
            adapter_backend: blurs.adapter_backend,
        }
    }

    pub(super) fn prepare(
        &self,
        device: &wgpu::Device,
        shader: &RuntimeShader,
        padded: &[f32; RuntimeShader::MAX_UNIFORMS],
        dest_viewport: (f32, f32, f32, f32),
        scissor: Option<TargetRect>,
    ) -> Option<(wgpu::RenderPipeline, TargetRect)> {
        if !shader_specialization_enabled() {
            return None;
        }
        let inner = flat_interior_rect(shader, padded, dest_viewport)?;
        let visible = scissor.map_or(Some(inner), |clip| intersect_target_rects(clip, inner))?;
        if u64::from(visible.2).checked_mul(u64::from(visible.3))? < MIN_INTERIOR_PIXELS {
            return None;
        }
        let interior = GlassInterior::of(padded);
        let pipeline = self.pipelines[interior as usize].when_ready(
            &self.recorder,
            &self.compiler,
            self.adapter_backend,
            || self.job(device, interior),
        )?;
        Some((pipeline.clone(), inner))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn pipelines(&self) -> impl Iterator<Item = &FixedPipeline> {
        self.pipelines.iter()
    }

    // Each pipeline with the job that builds it.
    pub(super) fn jobs<'a>(
        &'a self,
        device: &'a wgpu::Device,
    ) -> impl Iterator<Item = (&'a FixedPipeline, impl Fn() -> FixedPipelineJob + 'a)> {
        GlassInterior::ALL
            .map(|interior| {
                let pipeline = &self.pipelines[interior as usize];
                (pipeline, move || self.job(device, interior))
            })
            .into_iter()
    }

    fn job(&self, device: &wgpu::Device, interior: GlassInterior) -> FixedPipelineJob {
        fullscreen_pipeline_job(
            device,
            self.pipeline_cache.as_ref(),
            "Liquid Glass Interior Pipeline",
            ShaderEntry {
                shader: &self.shader,
                entries: (FULLSCREEN_VS, "glass_interior_fs"),
                constants: &[(
                    "INTERIOR_PANE",
                    f64::from(matches!(interior, GlassInterior::Pane)),
                )],
            },
            self.surface_format,
            (wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING, None),
        )
    }
}

pub(super) fn frame_strips_around(
    outer: TargetRect,
    inner: TargetRect,
) -> impl Iterator<Item = TargetRect> {
    let (ox0, oy0, ow, oh) = outer;
    let (ix0, iy0, _, ih) = inner;
    let ox1 = ox0 + ow;
    let oy1 = oy0 + oh;
    let ix1 = ix0 + inner.2;
    let iy1 = iy0 + ih;
    [
        (iy0 > oy0).then_some((ox0, oy0, ow, iy0 - oy0)),
        (oy1 > iy1).then_some((ox0, iy1, ow, oy1 - iy1)),
        (ix0 > ox0).then_some((ox0, iy0, ix0 - ox0, ih)),
        (ox1 > ix1).then_some((ix1, iy0, ox1 - ix1, ih)),
    ]
    .into_iter()
    .flatten()
}

fn is_zero(value: f32) -> bool {
    matches!(value.to_bits(), 0 | 0x8000_0000)
}

// The inset at which the inner rect lies `reach` inside a drop, whose round ends are `stretch` times
// as long as they are high.
fn drop_inset(radius: f32, reach: f32, stretch: f32) -> f32 {
    let depth = radius - reach;
    if depth <= 0.0 {
        return reach + 1.0;
    }
    let narrow = stretch.recip();
    let square = narrow * narrow + 1.0;
    let sum = radius * (narrow + 1.0);
    let rest = square * depth * depth - (radius * (1.0 - narrow)).powi(2);
    let corner = if rest > 0.0 {
        (sum - rest.sqrt()) / square
    } else {
        radius * stretch
    };
    corner.max(reach) + 1.0
}

fn round_rect_inset(radius: f32, reach: f32) -> f32 {
    let clamped_radius = radius.max(0.0);
    let corner = if clamped_radius > reach {
        reach + CORNER_PULL * (clamped_radius - reach)
    } else {
        reach
    };
    corner + 1.0
}

// The inset at which the corner of the inner rect lies `reach` inside an outline
// that `ellipse` blends from the rounded rect toward its ellipse. Both distances
// are convex, so the rest of the rect lies deeper than its corners.
fn ellipse_blend_inset(geom: &GlassGeometry, ellipse: f32, reach: f32) -> Option<f32> {
    let min_half = geom.half_w.min(geom.half_h);
    let radius = geom.corner_radius.clamp(0.0, min_half);
    let depth = |inset: f32| {
        let rounded = inset.min(radius - std::f32::consts::SQRT_2 * (radius - inset));
        let corner = (1.0 - inset / geom.half_w).hypot(1.0 - inset / geom.half_h);
        rounded + ((1.0 - corner) * min_half - rounded) * ellipse
    };
    let (mut near, mut far) = (0.0, min_half);
    if depth(far) < reach {
        return None;
    }
    for _ in 0..10 {
        let middle = 0.5 * (near + far);
        if depth(middle) < reach {
            near = middle;
        } else {
            far = middle;
        }
    }
    Some(far + 1.0)
}

fn non_negative_int_to_u32(value: f32) -> Option<u32> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let bits = value.to_bits();
    let Some(exp) = ((bits >> 23) & 0xff).checked_sub(127) else {
        return Some(0);
    };
    let mantissa = (bits & 0x007f_ffff) | 0x0080_0000;
    if let Some(right) = 23u32.checked_sub(exp) {
        Some(mantissa >> right)
    } else {
        let left = exp.checked_sub(23)?;
        (left <= 8).then(|| mantissa << left)
    }
}

struct GlassGeometry {
    center_x: f32,
    center_y: f32,
    half_w: f32,
    half_h: f32,
    corner_radius: f32,
    density: f32,
    optical_scale: f32,
}

fn glass_geometry(
    u: &[f32; RuntimeShader::MAX_UNIFORMS],
    eff_w: f32,
    eff_h: f32,
) -> Option<GlassGeometry> {
    let cover = u[0] <= 0.0 || u[1] <= 0.0;
    let (dp_x, dp_y, scale) = if cover {
        (1.0, 1.0, 1.0)
    } else {
        let dx = eff_w / u[0].max(1.0);
        let dy = eff_h / u[1].max(1.0);
        (dx, dy, dx.min(dy))
    };
    let density = u[99].max(1.0);
    let optical_scale = if cover { density } else { scale };
    if scale <= 0.0 || optical_scale <= 0.0 {
        return None;
    }
    let (center_x, center_y, rect_w, rect_h) = if cover {
        (eff_w * 0.5, eff_h * 0.5, eff_w, eff_h)
    } else {
        (u[2] * dp_x, u[3] * dp_y, u[4] * dp_x, u[5] * dp_y)
    };
    let corner_radius = if u[6] < 0.0 {
        0.5 * rect_w.min(rect_h)
    } else {
        u[6] * scale
    };
    Some(GlassGeometry {
        center_x,
        center_y,
        half_w: rect_w * 0.5,
        half_h: rect_h * 0.5,
        corner_radius,
        density,
        optical_scale,
    })
}

fn is_projected(u: &[f32; RuntimeShader::MAX_UNIFORMS]) -> bool {
    !is_zero(u[GLASS_OPTICAL_PROJECTION_UNIFORM])
        || !is_zero(u[GLASS_OPTICAL_PROJECTION_UNIFORM + 1])
}

fn supports_flat_interior(shader: &RuntimeShader, u: &[f32; RuntimeShader::MAX_UNIFORMS]) -> bool {
    let mode = u[130];
    is_liquid_glass_shader(shader)
        && u[180] > 0.5
        && is_zero(u[145])
        && !matches!(u[147].to_bits(), ONE_BITS | TWO_BITS)
        && !is_projected(u)
        && mode.is_finite()
        && (mode > 0.5 || u[96] <= 0.0)
        && LIQUID_GLASS_SPECIALIZATIONS
            .iter()
            .enumerate()
            .all(|(i, spec)| REQUIRED_INACTIVE_MASK & (1u64 << i) == 0 || (spec.inactive)(u))
}

fn apply_rounded_mask(
    u: &[f32; RuntimeShader::MAX_UNIFORMS],
    [left, top, right, bottom]: [f32; 4],
) -> Option<[f32; 4]> {
    if u[242] <= 0.5 || u[243] <= 0.5 {
        return Some([left, top, right, bottom]);
    }
    if !u[240..248].iter().copied().all(f32::is_finite) {
        return None;
    }
    let mask_r = u[244].max(u[245]).max(u[246]).max(u[247]);
    let mask_inset = round_rect_inset(mask_r, 0.5);
    Some([
        left.max(u[240] + mask_inset),
        top.max(u[241] + mask_inset),
        right.min(u[240] + u[242] - mask_inset),
        bottom.min(u[241] + u[243] - mask_inset),
    ])
}

fn bounds_to_target_rect(
    [left, top, right, bottom]: [f32; 4],
    (dest_x, dest_y, dest_w, dest_h): (f32, f32, f32, f32),
    (logical_w, logical_h): (f32, f32),
) -> Option<TargetRect> {
    if right <= left || bottom <= top {
        return None;
    }
    let px_per_reg_x = dest_w / logical_w;
    let px_per_reg_y = dest_h / logical_h;
    let x0 = non_negative_int_to_u32((dest_x + left * px_per_reg_x).ceil().max(0.0))?;
    let y0 = non_negative_int_to_u32((dest_y + top * px_per_reg_y).ceil().max(0.0))?;
    let x1 = non_negative_int_to_u32((dest_x + right * px_per_reg_x).floor().max(0.0))?;
    let y1 = non_negative_int_to_u32((dest_y + bottom * px_per_reg_y).floor().max(0.0))?;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

fn key_fill_height(u: &[f32; RuntimeShader::MAX_UNIFORMS], geom: &GlassGeometry) -> Option<f32> {
    let scale = if u[141] > 0.5 {
        geom.optical_scale
    } else {
        geom.density
    };
    let height = u[135].max(0.0) * scale;
    let active = height > 0.0;
    let invalid = (u[135] > 0.0 && !active) || (!active && u[132] <= 0.5 && u[11] > 0.0);
    (!invalid).then_some(height)
}

fn flat_interior_rect(
    shader: &RuntimeShader,
    u: &[f32; RuntimeShader::MAX_UNIFORMS],
    dest_viewport: (f32, f32, f32, f32),
) -> Option<TargetRect> {
    if !supports_flat_interior(shader, u) {
        return None;
    }
    let (dest_x, dest_y, dest_w, dest_h) = dest_viewport;
    let (logical_w, logical_h) = (u[252], u[253]);
    let (eff_x, eff_y, eff_w, eff_h) = (u[248], u[249], u[250], u[251]);
    let inputs = [
        dest_x, dest_y, dest_w, dest_h, logical_w, logical_h, eff_x, eff_y, eff_w, eff_h,
    ];
    if !inputs.into_iter().all(f32::is_finite)
        || dest_w.min(dest_h) <= 0.0
        || logical_w.min(logical_h) <= 2.0
    {
        return None;
    }
    let geom = glass_geometry(u, eff_w, eff_h)?;
    let key_fill = key_fill_height(u, &geom)?;
    let min_half = geom.half_w.min(geom.half_h);
    let reach =
        edge_reach(
            u,
            min_half.max(1.0),
            geom.optical_scale,
            geom.density,
            key_fill,
        ) + (u[32].abs() * WOBBLE_PULL + u[26].abs() * BULGE_PULL + u[GLASS_RIPPLE_UNIFORM])
            * geom.optical_scale;
    if !reach.is_finite() {
        return None;
    }
    let ellipse = u[110].clamp(0.0, 1.0);
    let inset = if ellipse > 0.0 {
        ellipse_blend_inset(&geom, ellipse, reach)?
    } else if u[GLASS_DROP_UNIFORM] > 0.0 {
        let stretch = 1.0 + 0.5 * u[GLASS_DROP_UNIFORM];
        drop_inset(geom.corner_radius.clamp(0.0, min_half), reach, stretch)
    } else {
        round_rect_inset(geom.corner_radius.min(min_half), reach)
    };
    let raw = [
        (eff_x + geom.center_x - (geom.half_w - inset)).max(1.0),
        (eff_y + geom.center_y - (geom.half_h - inset)).max(1.0),
        (eff_x + geom.center_x + (geom.half_w - inset)).min(logical_w - 1.0),
        (eff_y + geom.center_y + (geom.half_h - inset)).min(logical_h - 1.0),
    ];
    let masked = apply_rounded_mask(u, raw)?;
    bounds_to_target_rect(masked, dest_viewport, (logical_w, logical_h))
}

fn edge_reach(
    u: &[f32; RuntimeShader::MAX_UNIFORMS],
    inradius: f32,
    optical_scale: f32,
    density: f32,
    key_fill_height: f32,
) -> f32 {
    let mode = u[130];
    let surface_refraction = mode > 0.5 && mode < 1.5;
    let edge_lens = mode >= 1.5;
    let phys_scale = if surface_refraction {
        density
    } else {
        optical_scale
    };
    let lens_refraction = if u[101] > 0.5 {
        u[98].max(0.0) * phys_scale
    } else {
        inradius * u[9].max(0.0)
    }
    .max(0.001);
    let gradient_extent = GRADIENT_EXTENT_DP * optical_scale;
    let edge_extent = EDGE_EXTENT_DP * optical_scale;
    let rim_style = u[28].clamp(0.0, 1.0);
    let guard_ramp = (lens_refraction * 0.25).max(MIN_BAND_WIDTH_PX);
    let guard_border_ramp =
        (lens_refraction / (16.0 - 8.0 * rim_style).max(1.0)).max(MIN_LINE_WIDTH_PX);
    let meniscus = if rim_style <= 0.0 {
        0.0
    } else {
        1.5 * gradient_extent + guard_ramp
    };
    let rim_reach = meniscus
        .max(gradient_extent.max(MIN_BAND_WIDTH_PX))
        .max(edge_extent.max(MIN_LINE_WIDTH_PX) + guard_border_ramp)
        + 1.0;
    let coverage_ramp = (lens_refraction / 32.0).max(MIN_BAND_WIDTH_PX);
    let index_spread = u[95].clamp(0.0, 2.0) * 0.22;
    let mut reach = rim_reach.max(coverage_ramp).max(0.5).max(key_fill_height);
    if surface_refraction || u[95] > 0.0 || (!edge_lens && rim_style > 0.0 && !is_zero(u[17])) {
        reach = reach.max(lens_refraction * (1.0 + index_spread));
    }
    if edge_lens {
        let spectrum_extent = if u[155] > 0.5 {
            u[154] * optical_scale
        } else {
            lens_refraction
        };
        reach = reach.max(spectrum_extent);
        if mode > 2.5 {
            reach = reach.max(u[182] * optical_scale);
            if u[131] > 0.0 {
                reach = reach.max(lens_refraction);
            }
        }
    }
    let contour_height = u[196] * optical_scale;
    if contour_height > 0.0 && u[198] > 0.0 {
        reach = reach.max(u[197] * optical_scale + contour_height + 0.5);
    }
    let specular_height = u[205] * optical_scale;
    if specular_height > 0.0 {
        reach = reach.max((specular_height + 0.5).max(u[210] * optical_scale));
    }
    reach = reach.max(u[GLASS_INNER_RIM_UNIFORM] * INNER_RIM_REACH * optical_scale);
    if u[147].to_bits() != THREE_BITS && !is_zero(u[142]) {
        let start = u[143] * density;
        let end = u[144] * density;
        if end > start {
            reach = reach.max(end);
        }
    }
    reach
}
