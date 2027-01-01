// Whether two sets of motion inputs draw the same glass.

use cranpose_ui_graphics::Color;

use crate::{
    glass_lens::GlassLean,
    glass_morph::glass_morphs_match,
    glass_ripple::GlassRipple,
    material::{GlassDynamics, GlassRefraction, GlassShadow},
};

pub(crate) fn glass_dynamics_match(a: &GlassDynamics, b: &GlassDynamics) -> bool {
    let bits = |d: &GlassDynamics| {
        let GlassDynamics {
            contact_light,
            refraction,
            shadow,
            ring_shadow,
            edge_return_depth_dp,
            optical_projection,
            activity,
            resting_tint,
            highlight_boost,
            saturation_boost,
            tint_alpha_multiplier,
            tint_crossfade,
            morph: _,
            touch,
            touch_radius_dp,
            growth,
            press_depth,
            ripple,
            lean,
        } = d;
        (
            (
                contact_light.to_bits(),
                ripple.map(GlassRipple::to_bits),
                lean.map(GlassLean::to_bits),
                ring_shadow.map(|(ring, width)| (shadow_bits(ring), width.to_bits())),
                tint_crossfade.map(|(Color(r, g, b, a), p)| [r, g, b, a, p].map(f32::to_bits)),
            ),
            refraction.map(|refraction| {
                match refraction {
                    GlassRefraction::Radial => [0.0, 0.0, 0.0, 0.0],
                    GlassRefraction::Surface { reach_dp } => [1.0, reach_dp, 0.0, 0.0],
                    GlassRefraction::EdgeLens { reach_dp } => [2.0, reach_dp, 0.0, 0.0],
                    GlassRefraction::LayeredSurface {
                        reach_dp,
                        return_reach_dp,
                        return_depth_dp,
                    } => [3.0, reach_dp, return_reach_dp, return_depth_dp],
                }
                .map(f32::to_bits)
            }),
            shadow.map(shadow_bits),
            edge_return_depth_dp.map(f32::to_bits),
            optical_projection.map(|(x, y)| [x, y].map(f32::to_bits)),
            activity.map(f32::to_bits),
            resting_tint.map(|Color(r, g, b, a)| [r, g, b, a].map(f32::to_bits)),
            [*highlight_boost, *saturation_boost].map(f32::to_bits),
            tint_alpha_multiplier.map(f32::to_bits),
            touch.map(|(x, y, strength)| [x, y, strength].map(f32::to_bits)),
            press_depth.map(f32::to_bits),
            [*touch_radius_dp, *growth].map(|value| value.map(f32::to_bits)),
        )
    };
    bits(a) == bits(b)
        && match (&a.morph, &b.morph) {
            (None, None) => true,
            (Some(a), Some(b)) => glass_morphs_match(a, b),
            _ => false,
        }
}

fn shadow_bits(shadow: GlassShadow) -> [u32; 7] {
    [
        shadow.color.r(),
        shadow.color.g(),
        shadow.color.b(),
        shadow.color.a(),
        shadow.radius,
        shadow.offset_y,
        shadow.spread,
    ]
    .map(f32::to_bits)
}
