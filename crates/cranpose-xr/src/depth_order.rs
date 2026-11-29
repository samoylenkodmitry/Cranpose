//! The order in which panels draw: the farthest from the head first, so that a nearer panel covers
//! a farther one.

use std::f32::consts::PI;

use crate::{
    METERS_PER_DP, Pose,
    space::{PanelSlot, Shape},
    vector::sub,
};

// Margin around a curved panel's arc and height when checking whether another panel sits in front
// of or behind its curved surface, and radial tolerance to treat concentric surfaces as tied.
const ARC_MARGIN: f32 = 1e-3;
const RADIUS_EPS: f32 = 1e-4;

// How far the head is from the plane of the panel at `layer`, along the panel's normal. The
// distance to the panel's center would put a small panel at the edge of a large surface behind
// that surface, because the edge lies farther from the head than the center does. The plane's
// distance ignores where on the plane the panel sits, and it does not change when the head
// turns.
pub(crate) fn plane_distance(head: [f32; 3], layer: &Pose) -> f32 {
    let normal = layer.rotate([0.0, 0.0, 1.0]);
    let from_layer = sub(head, layer.position);
    (normal[0] * from_layer[0] + normal[1] * from_layer[1] + normal[2] * from_layer[2]).abs()
}

// Sorts `layers` in place from the one farthest from `head` to the one nearest. The compositor
// draws layers in list order, so the last one covers the others. The sort neither allocates nor
// keeps a list between frames.
//
// An initial pass orders by each layer's center plane distance. A second pass checks curved
// panels against panels whose centers lie within their arc: on a wide cylinder the sides bend
// far forward of the center tangent plane, so a panel or cursor resting on the concave side near
// an edge must stay after the curved panel even when the head leans away from that edge.
pub(crate) fn sort_back_to_front(layers: &mut [PanelSlot], head: [f32; 3]) {
    layers.sort_unstable_by(|a, b| {
        plane_distance(head, &b.pose).total_cmp(&plane_distance(head, &a.pose))
    });
    enforce_curved_order(layers, head);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Behind,
    InFront,
}

fn curved_side(head: [f32; 3], curved: &PanelSlot, other: &PanelSlot) -> Option<Side> {
    let Shape::Curved { radius } = curved.shape else {
        return None;
    };
    let [width, height] = curved.size().map(|dp| dp * METERS_PER_DP);
    let half_angle = (width / (2.0 * radius)).min(PI);
    let local_other = curved
        .pose
        .unrotate(sub(other.pose.position, curved.pose.position));
    if local_other[1].abs() > height / 2.0 + ARC_MARGIN {
        return None;
    }
    let other_angle = local_other[0].atan2(radius - local_other[2]);
    if other_angle.abs() > half_angle + ARC_MARGIN {
        return None;
    }
    let other_r = local_other[0].hypot(local_other[2] - radius);
    if (other_r - radius).abs() <= RADIUS_EPS {
        return None;
    }
    let local_head = curved.pose.unrotate(sub(head, curved.pose.position));
    let head_r = local_head[0].hypot(local_head[2] - radius);
    let head_sees_front =
        head_r < radius || local_head[0].atan2(radius - local_head[2]).abs() > half_angle;
    if other_r < radius {
        Some(if head_sees_front {
            Side::InFront
        } else {
            Side::Behind
        })
    } else if head_sees_front {
        Some(Side::Behind)
    } else {
        (other_r < head_r).then_some(Side::InFront)
    }
}

fn enforce_curved_order(layers: &mut [PanelSlot], head: [f32; 3]) {
    if !layers
        .iter()
        .any(|slot| matches!(slot.shape, Shape::Curved { .. }))
    {
        return;
    }
    let len = layers.len();
    for _ in 0..len {
        let mut changed = false;
        let mut i = 0;
        while i < len {
            let curved = layers[i];
            if !matches!(curved.shape, Shape::Curved { .. }) {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < len {
                if curved_side(head, &curved, &layers[j]) == Some(Side::Behind) {
                    layers[i..=j].rotate_right(1);
                    i += 1;
                    changed = true;
                }
                j += 1;
            }
            let end = i;
            let mut k = 0;
            while k < i {
                if curved_side(head, &curved, &layers[k]) == Some(Side::InFront) {
                    layers[k..=end].rotate_left(1);
                    i -= 1;
                    changed = true;
                } else {
                    k += 1;
                }
            }
            i += 1;
        }
        if !changed {
            break;
        }
    }
}

#[cfg(test)]
#[path = "tests/depth_order_tests.rs"]
mod tests;
