use cranpose_ui_graphics::{Rect, RenderEffect, SubstrateSpec};

/// The most taps a blur pass takes on one side of a pixel; a kernel wider
/// than this in scratch texels truncates there.
pub const BLUR_MAX_TAPS: u32 = 32;

/// The block of device pixels one scratch texel of a blur stands for: a
/// wide blur runs at a coarser grid, its kernel scaled with it.
pub fn blur_scratch_block(radius_px: f32) -> u32 {
    if radius_px < 6.0 {
        1
    } else if radius_px < 16.0 {
        2
    } else {
        4
    }
}

/// The block of device pixels one scratch texel of a blurred substrate stands
/// for.
pub fn substrate_scratch_block(radius_px: f32) -> u32 {
    if radius_px < 3.0 {
        1
    } else if radius_px < 8.0 {
        2
    } else {
        4
    }
}

/// Largest coarse blur downsample block used anywhere in `effect`.
pub fn effect_blur_block(effect: &RenderEffect) -> u32 {
    match effect {
        RenderEffect::Blur {
            radius_x, radius_y, ..
        } => blur_scratch_block(radius_x.max(*radius_y)),
        RenderEffect::Offset { .. } => 1,
        RenderEffect::Shader { shader } => shader
            .substrates()
            .iter()
            .map(|spec| match spec {
                SubstrateSpec::Blur { radius_px } | SubstrateSpec::WideBlur { radius_px } => {
                    substrate_scratch_block(*radius_px)
                }
                SubstrateSpec::Average { .. }
                | SubstrateSpec::Mean
                | SubstrateSpec::Tail { .. } => 1,
            })
            .max()
            .unwrap_or(1),
        RenderEffect::Chain { first, second } => {
            effect_blur_block(first).max(effect_blur_block(second))
        }
    }
}

/// Expands device-pixel capture rectangle `rect` outward from `anchor`'s
/// floored device origin so leading padding and total pixel span are whole
/// multiples of `effect`'s coarse blur downsample block.
pub fn align_capture_to_blur_grid(effect: &RenderEffect, anchor: Rect, rect: Rect) -> Rect {
    let block = effect_blur_block(effect);
    if block <= 1 {
        return rect;
    }
    let step = block as f32;
    let align_axis = |origin: f32, start: f32, extent: f32| {
        let base = origin.floor();
        let leading = ((base - start.floor()) / step).ceil() * step;
        let aligned_start = base - leading;
        let end = (start + extent).ceil().max(aligned_start);
        let span = ((end - aligned_start) / step).ceil() * step;
        (aligned_start, span)
    };
    let (x, width) = align_axis(anchor.x, rect.x, rect.width);
    let (y, height) = align_axis(anchor.y, rect.y, rect.height);
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Returns `lhs` grown to cover `rhs`. A `rhs` with no area leaves `lhs` unchanged, and a
/// `None` `lhs` becomes `rhs`.
pub fn union_rect(lhs: Option<Rect>, rhs: Rect) -> Option<Rect> {
    if rhs.width <= 0.0 || rhs.height <= 0.0 {
        return lhs;
    }

    Some(match lhs {
        Some(current) => current.union(rhs),
        None => rhs,
    })
}

/// How far, in device pixels, a blur of `radius_px` carries a source pixel:
/// the kernel's taps at the scratch grid, the block each scratch texel
/// averages on the way down and interpolates on the way back, and the
/// source's own antialiased pixel, rounded up to whole blocks so the
/// scratch grid sits on the source the same way whatever the margin. Past
/// this distance the blur is exactly zero, so nothing reads or draws
/// beyond it.
pub fn blur_reach_px(radius_px: f32) -> f32 {
    if radius_px.is_nan() || radius_px <= 0.0 {
        return 1.0;
    }
    let block = blur_scratch_block(radius_px) as f32;
    let reach = radius_px.min(BLUR_MAX_TAPS as f32 * block) + 3.0 * block + 1.0;
    (reach / block).ceil() * block
}

/// [`blur_reach_px`] in logical pixels for a blur of `blur_radius` logical
/// pixels drawn at `scale` device pixels per logical pixel.
pub fn blur_reach(blur_radius: f32, scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    blur_reach_px(blur_radius.max(0.0) * scale) / scale
}

/// An upper bound on [`blur_reach`] for every finite scale at least
/// `minimum_scale`. A nonpositive or nonfinite minimum has no finite bound.
pub fn blur_reach_for_minimum_scale(blur_radius: f32, minimum_scale: f32) -> f32 {
    if !minimum_scale.is_finite() || minimum_scale <= 0.0 {
        return f32::INFINITY;
    }

    let radius = blur_radius.max(0.0);
    let minimum = f64::from(minimum_scale);
    let max_block = f64::from(blur_scratch_block(f32::INFINITY));
    let additive_bound = f64::from(radius) + (4.0 * max_block + 1.0) / minimum;
    let saturated_bound = f64::from(blur_reach_px(f32::INFINITY)) / minimum;
    let bound = additive_bound.min(saturated_bound);
    let rounded = bound as f32;
    if rounded.is_finite() && f64::from(rounded) < bound {
        f32::from_bits(rounded.to_bits() + 1)
    } else {
        rounded
    }
}

/// Grows `rect` on every side by the reach of a blur of `blur_radius` logical pixels drawn at
/// `scale` device pixels per logical pixel, then intersects it with `clip` when one is given.
/// Returns `None` when the grown rectangle does not meet `clip`.
pub fn expand_blurred_rect(
    mut rect: Rect,
    blur_radius: f32,
    scale: f32,
    clip: Option<Rect>,
) -> Option<Rect> {
    let blur_margin = blur_reach(blur_radius, scale);
    rect.x -= blur_margin;
    rect.y -= blur_margin;
    rect.width += blur_margin * 2.0;
    rect.height += blur_margin * 2.0;
    if let Some(clip) = clip {
        rect = rect.intersect(clip)?;
    }
    Some(rect)
}

#[cfg(test)]
#[path = "tests/geometry_tests.rs"]
mod tests;

/// The tap pairs of a kernel of `BLUR_MAX_TAPS` taps: the taps at i and
/// i + 1 on one side share one bilinear fetch.
pub const BLUR_TAP_PAIRS: usize = (BLUR_MAX_TAPS / 2) as usize;

/// One pair of kernel taps on one side of the pixel: the Gaussian weights of
/// the inner and outer tap, and the one bilinear fetch that stands for both,
/// its `offset` in taps from the pixel and its `weight` their sum. The outer
/// weight is zero past an odd tap count, which leaves the fetch on the inner
/// tap alone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlurTapPair {
    /// Gaussian weight of the inner tap, the nearer to the pixel.
    pub inner: f32,
    /// Gaussian weight of the outer tap, zero when the kernel has an odd tap count.
    pub outer: f32,
    /// Distance in taps from the pixel at which the single bilinear fetch samples.
    pub offset: f32,
    /// Combined weight of the two taps, the sum of `inner` and `outer`.
    pub weight: f32,
}

/// Where a pixel of a blur pass stands on the texels that the pass reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KernelCentre {
    /// On the centre of a texel.
    Texel,
    /// Between two texels, as in a pass whose pixels stand for an even number of
    /// texels each. The fetch in the middle takes half of either. A pass that
    /// drops the taps outside its region needs its pixels on texels.
    Corner,
}

/// The separable Gaussian kernel of a blur of `radius` source texels as the
/// blur pass samples it: `pair_count` pairs on each side, `total_weight` the
/// kernel's sum with the centre tap's one, computed once per draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurKernel {
    /// Tap pairs for one side of the pixel, ordered from the pixel outward.
    pub pairs: [BlurTapPair; BLUR_TAP_PAIRS],
    /// Number of entries of `pairs` in use; the rest are zero.
    pub pair_count: u32,
    /// Sum of every tap weight on both sides plus the centre tap, which is one.
    pub total_weight: f32,
}

impl BlurKernel {
    /// The kernel of a blur of `radius` texels: sigma is half the radius,
    /// the taps on one side its ceiling, at most `BLUR_MAX_TAPS`.
    pub fn of_radius(radius: f32, centre: KernelCentre) -> Self {
        let radius = radius.max(0.0);
        let sigma = (radius * 0.5).max(0.001);
        let tap_count = (radius.ceil() as u32).min(BLUR_MAX_TAPS);
        let inv_2sigma2 = 1.0 / (2.0 * sigma * sigma);
        let mut pairs = [BlurTapPair::default(); BLUR_TAP_PAIRS];
        let mut total_weight = 1.0f32;
        let mut pair_count = 0;
        let (first, mut taken) = match centre {
            KernelCentre::Texel => (1.0, 0.0),
            KernelCentre::Corner => (0.5, 0.5),
        };
        for i in (0..tap_count).step_by(2) {
            let fi = first + i as f32;
            let fj = fi + 1.0;
            let inner = ((-(fi * fi) * inv_2sigma2).exp() - std::mem::take(&mut taken)).max(0.0);
            let outer = if i + 1 < tap_count {
                (-(fj * fj) * inv_2sigma2).exp()
            } else {
                0.0
            };
            total_weight += 2.0 * (inner + outer);
            let weight = inner + outer;
            let offset = if weight > 0.0 {
                (fi * inner + fj * outer) / weight
            } else {
                0.0
            };
            pairs[pair_count] = BlurTapPair {
                inner,
                outer,
                offset,
                weight,
            };
            pair_count += 1;
        }
        Self {
            pairs,
            pair_count: pair_count as u32,
            total_weight,
        }
    }
}

#[cfg(test)]
#[path = "tests/geometry_blur_kernel_tests.rs"]
mod blur_kernel_tests;
