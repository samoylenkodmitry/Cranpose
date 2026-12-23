// The rings around the pictures.

use std::f32::consts::TAU;

use super::super::{
    painter::{noise, Painter},
    trace::straight,
};

// A circle a hand drew: its radius wanders, and its ends pass each other.
fn hand_circle(radius: f32, start: f32, seed: u32) -> Vec<(f32, f32)> {
    const STEPS: usize = 56;
    (0..=STEPS + 1)
        .map(|step| {
            let angle = start + step as f32 / STEPS as f32 * TAU;
            let wander = 0.5 * noise(angle * 1.1, 0.0, seed) + 0.012 * step as f32;
            let reach = radius + wander;
            (50.0 + reach * angle.cos(), 50.0 + reach * angle.sin())
        })
        .collect()
}

pub(super) fn double_ring(painter: &mut Painter) {
    let outer = straight(&hand_circle(40.5, 2.2, 21));
    painter.stroke(&outer, [1.9, 1.3, 2.2], 0.8);
    let inner = straight(&hand_circle(37.6, 0.7, 22));
    painter.stroke(&inner, [0.9, 0.7, 1.0], 0.55);
}

pub(super) fn scalloped_ring(painter: &mut Painter) {
    const LOBES: usize = 12;
    const STEPS: usize = 8;
    let lobe = |radius: f32, depth: f32| -> Vec<(f32, f32)> {
        (0..=LOBES * STEPS)
            .map(|step| {
                let turn = step as f32 / (LOBES * STEPS) as f32;
                let angle = turn * TAU - 0.4;
                let bulge = (turn * LOBES as f32 * TAU * 0.5).sin().abs();
                let reach = radius + depth * bulge;
                (50.0 + reach * angle.cos(), 50.0 + reach * angle.sin())
            })
            .collect()
    };
    painter.stroke(&straight(&lobe(37.0, 4.2)), [1.4, 1.2, 1.7], 0.75);
    painter.stroke(&straight(&lobe(34.6, 3.6)), [0.7, 0.6, 0.8], 0.45);
}
