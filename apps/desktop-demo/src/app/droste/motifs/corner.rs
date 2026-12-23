// The ornament where four tiles meet: a flower of eight points, of which
// each tile holds a quarter.

use std::f32::consts::TAU;

use super::super::{painter::Painter, trace::from};

// The side of the square the ornament fills, in units of a tile's hundred.
pub(in super::super) const CORNER_UNITS: f32 = 40.0;

pub(in super::super) fn corner_flower(painter: &mut Painter) {
    let middle = CORNER_UNITS * 0.5;
    for point in 0..16 {
        let long = point % 2 == 0;
        let turn = point as f32 / 16.0 * 360.0 + 11.0;
        let (length, width, tone) = if long {
            (17.5, 3.1, 0.85)
        } else {
            (12.0, 1.9, 0.6)
        };
        let petal = from(2.0, 0.0)
            .bend(length * 0.45, -width, length, 0.0)
            .bend(length * 0.45, width, 2.0, 0.0)
            .placed(middle, middle, turn, 1.0);
        painter.shape(&petal, 0.8, tone);
    }
    for seed in 0..6 {
        let angle = seed as f32 / 6.0 * TAU;
        painter.dot(middle + 2.6 * angle.cos(), middle + 2.6 * angle.sin(), 0.9);
    }
}
