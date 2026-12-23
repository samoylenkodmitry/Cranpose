// The light on the wall. Each copy hangs in the light of an hour later than
// the copy around it: a cool day, a warm afternoon, a blue dusk, a night
// lit by the lamp on the frame, a morning, and the day again.

use std::sync::{Arc, LazyLock};

use cranpose_ui::{
    space::{Material, Shaded},
    Point, Rect,
};

use super::plan::WallPlan;

// The light of an hour.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hour {
    // What reaches the wall out of the sun, and how much the lamp burns.
    shade: [f32; 4],
    // What the sun adds where it falls through the window.
    sun: [f32; 4],
}

const HOURS: [Hour; 5] = [
    // Day.
    Hour {
        shade: [0.78, 0.83, 0.90, 0.0],
        sun: [0.30, 0.27, 0.20, 0.0],
    },
    // Afternoon.
    Hour {
        shade: [0.78, 0.66, 0.50, 0.0],
        sun: [0.42, 0.30, 0.13, 0.0],
    },
    // Dusk.
    Hour {
        shade: [0.38, 0.46, 0.80, 0.16],
        sun: [0.14, 0.12, 0.14, 0.0],
    },
    // Night.
    Hour {
        shade: [0.15, 0.19, 0.38, 1.0],
        sun: [0.05, 0.07, 0.12, 0.0],
    },
    // Morning.
    Hour {
        shade: [0.72, 0.70, 0.74, 0.02],
        sun: [0.36, 0.29, 0.20, 0.0],
    },
];

// A light that spreads from a tapped tile over every copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ripple {
    // Where it started, in shares of the wall.
    pub from: Point,
    // How far it reaches, in shares of the wall's width.
    pub reach: f32,
    // From 0, gone, to 1.
    pub strength: f32,
}

impl Ripple {
    pub(super) const NONE: Self = Self {
        from: Point { x: 0.0, y: 0.0 },
        reach: 0.0,
        strength: 0.0,
    };
}

// The light `hours` after the first day began.
fn light(hours: f32) -> Hour {
    let count = HOURS.len() as f32;
    let hours = hours.rem_euclid(count);
    let since = hours.floor();
    let share = hours - since;
    let share = share * share * (3.0 - 2.0 * share);
    let at = |hour: f32| {
        HOURS
            .iter()
            .zip(0_u8..)
            .find(|(_, index)| (f32::from(*index) - hour.rem_euclid(count)).abs() < 0.5)
            .map_or(HOURS[0], |(hour, _)| *hour)
    };
    let (from, to) = (at(since), at(since + 1.0));
    let mixed = |from: [f32; 4], to: [f32; 4]| {
        std::array::from_fn(|index| from[index] + (to[index] - from[index]) * share)
    };
    Hour {
        shade: mixed(from.shade, to.shade),
        sun: mixed(from.sun, to.sun),
    }
}

// What `light.wgsl` reads for the copy `depth` steps in, on a wall that
// winds by `wind`.
fn light_params(plan: &WallPlan, depth: i32, wind: f32, ripple: Ripple) -> [f32; Shaded::PARAMS] {
    let mut params = [0.0; Shaded::PARAMS];
    let middle = light(depth as f32);
    params[..4].copy_from_slice(&middle.shade);
    params[4..8].copy_from_slice(&middle.sun);
    params[7] = wind;
    if wind > 0.0 {
        let (start, end) = (
            light(depth as f32 - 0.5 * wind),
            light(depth as f32 + 0.5 * wind),
        );
        for index in 0..4 {
            params[8 + index] = end.shade[index] - start.shade[index];
            params[12 + index] = end.sun[index] - start.sun[index];
            params[16 + index] = end.shade[index] + start.shade[index] - 2.0 * middle.shade[index];
            params[20 + index] = end.sun[index] + start.sun[index] - 2.0 * middle.sun[index];
        }
    }
    params[24..28].copy_from_slice(&[ripple.from.x, ripple.from.y, ripple.reach, ripple.strength]);
    params[28] = plan.size.height / plan.size.width;
    params[29] = (plan.lamp.y + plan.lamp.height * 0.5) / plan.size.height;
    params
}

// The surface of the copy `depth` steps in, on a wall that winds by `wind`.
pub(super) fn copy_material(plan: &WallPlan, depth: i32, wind: f32, ripple: Ripple) -> Material {
    static SHADER: LazyLock<Arc<str>> =
        LazyLock::new(|| Arc::from(cranpose_ui::include_wgsl!("light.wgsl", "hours.wgsl")));
    let mut params = light_params(plan, depth, wind, ripple);
    params[30] = plan.focus().y / plan.size.height;
    Material::Shaded(Shaded::new(Arc::clone(&SHADER), params))
}

// The surface of what hangs over `place` on that copy.
pub(super) fn slab_material(
    plan: &WallPlan,
    place: Rect,
    (depth, wind, ripple): (i32, f32, Ripple),
) -> Material {
    static SHADER: LazyLock<Arc<str>> =
        LazyLock::new(|| Arc::from(cranpose_ui::include_wgsl!("light.wgsl", "slab.wgsl")));
    let mut params = light_params(plan, depth, wind, ripple);
    params[15] = place.x / plan.size.width;
    params[23] = place.y / plan.size.height;
    params[30] = place.width / plan.size.width;
    params[31] = place.height / plan.size.height;
    Material::Shaded(Shaded::new(Arc::clone(&SHADER), params))
}

// The surface of a digit on the plate of the copy `depth` steps in.
pub(super) fn digit_material(depth: i32) -> Material {
    static SHADER: LazyLock<Arc<str>> =
        LazyLock::new(|| Arc::from(cranpose_ui::include_wgsl!("numeral.wgsl")));
    let mut params = [0.0; Shaded::PARAMS];
    params[..4].copy_from_slice(&light(depth as f32).shade);
    Material::Shaded(Shaded::new(Arc::clone(&SHADER), params))
}
