// Flowers: a spray of tulips, a daisy and the star that is half a flower.

use super::super::{
    painter::Painter,
    trace::{curve, from, round, Trace},
};

// A tulip's head of three petals that opens upward from (`x`, `y`), turned
// by `degrees`.
pub(super) fn tulip_head(painter: &mut Painter, (x, y): (f32, f32), degrees: f32, scale: f32) {
    let place = |trace: Trace| trace.placed(x, y, degrees, scale);
    let left = place(
        from(0.0, 0.0)
            .bend(-8.5, -3.0, -7.0, -15.5)
            .bend(-3.0, -11.0, -1.0, -8.0)
            .bend(-1.5, -4.0, 0.0, 0.0),
    );
    let right = place(
        from(0.0, 0.0)
            .bend(8.5, -3.0, 7.0, -15.5)
            .bend(3.0, -11.0, 1.0, -8.0)
            .bend(1.5, -4.0, 0.0, 0.0),
    );
    let middle = place(
        from(0.0, 0.0)
            .bend(-5.5, -7.0, 0.0, -17.0)
            .bend(5.5, -7.0, 0.0, 0.0),
    );
    painter.shape(&left, 1.0 * scale, 0.62);
    painter.shape(&right, 1.0 * scale, 0.75);
    painter.wipe(&middle);
    painter.shape(&middle, 1.0 * scale, 0.4);
    for (from_x, to_x) in [(-1.1, -0.6), (1.1, 0.6)] {
        let vein = place(from(from_x, -3.0).line(to_x, -11.0));
        painter.faint(&vein, 0.7 * scale);
    }
}

// A long leaf from (`x`, `y`) with its point at (`tip_x`, `tip_y`), swung
// out by `swing`.
pub(in super::super) fn blade(
    painter: &mut Painter,
    (x, y): (f32, f32),
    (tip_x, tip_y): (f32, f32),
    (swing, width): (f32, f32),
) {
    let (dx, dy) = (tip_x - x, tip_y - y);
    let length = dx.hypot(dy).max(1.0);
    let (nx, ny) = (-dy / length, dx / length);
    let middle = |out: f32| {
        (
            x + dx * 0.5 + nx * (swing + out),
            y + dy * 0.5 + ny * (swing + out),
        )
    };
    let (upper, lower, rib) = (middle(width), middle(-width), middle(0.0));
    let leaf = from(x, y)
        .bend(upper.0, upper.1, tip_x, tip_y)
        .bend(lower.0, lower.1, x, y);
    painter.wipe(&leaf);
    painter.shape(&leaf, 0.9, 0.62);
    painter.faint(&from(x, y).bend(rib.0, rib.1, tip_x, tip_y), 0.7);
}

pub(super) fn tulips(painter: &mut Painter) {
    painter.ink(&curve(&[(50.0, 78.0), (50.0, 62.0), (50.0, 44.0)]), 1.5);
    painter.ink(&curve(&[(50.0, 76.0), (43.0, 62.0), (33.0, 50.0)]), 1.3);
    painter.ink(&curve(&[(50.0, 76.0), (57.0, 62.0), (67.0, 51.0)]), 1.3);
    blade(painter, (49.0, 77.0), (27.0, 63.0), (5.0, 3.6));
    blade(painter, (51.0, 77.0), (73.0, 64.0), (-5.0, 3.6));
    blade(painter, (49.5, 72.0), (41.0, 52.0), (3.0, 2.6));
    tulip_head(painter, (50.0, 44.0), 0.0, 1.15);
    tulip_head(painter, (33.5, 51.0), -30.0, 0.95);
    tulip_head(painter, (66.5, 52.0), 30.0, 0.95);
    painter.dot(41.0, 29.0, 0.9);
    painter.dot(60.0, 30.0, 0.9);
}

// Petals around (`x`, `y`): `count` of them, from `inner` to `outer`.
pub(super) fn corolla(
    painter: &mut Painter,
    (x, y): (f32, f32),
    (inner, outer, width): (f32, f32, f32),
    (count, turn): (u16, f32),
) {
    for petal in 0..count {
        let degrees = turn + f32::from(petal) * 360.0 / f32::from(count);
        let long = if petal % 2 == 0 { 1.0 } else { 0.9 };
        let reach = outer * long;
        let shape = from(inner, 0.0)
            .bend(inner + (reach - inner) * 0.6, -width * 1.5, reach, 0.0)
            .bend(inner + (reach - inner) * 0.6, width * 1.5, inner, 0.0)
            .placed(x, y, degrees, 1.0);
        painter.shape(&shape, 0.8, 0.42);
        let vein = from(inner + 0.5, 0.0)
            .line(inner + (reach - inner) * 0.6, 0.0)
            .placed(x, y, degrees, 1.0);
        painter.faint(&vein, 0.8);
    }
}

// A flower's middle, dark at its rim and dotted.
pub(super) fn flower_eye(painter: &mut Painter, (x, y): (f32, f32), radius: f32) {
    let rim = round(x, y, radius);
    painter.wipe(&rim);
    painter.shape(&rim, 0.9, 0.5);
    for (dx, dy) in [
        (-0.35, -0.3),
        (0.35, -0.25),
        (0.0, 0.35),
        (-0.45, 0.3),
        (0.5, 0.3),
    ] {
        painter.dot(x + dx * radius, y + dy * radius, 0.13 * radius);
    }
}

pub(super) fn daisy(painter: &mut Painter) {
    corolla(painter, (50.0, 48.0), (5.0, 27.0, 4.2), (12, 8.0));
    flower_eye(painter, (50.0, 48.0), 6.0);
    for degrees in [23.0, 83.0, 143.0, 203.0, 263.0, 323.0] {
        let hair = from(26.0, 0.0)
            .line(31.5, 0.0)
            .placed(50.0, 48.0, degrees, 1.0);
        painter.faint(&hair, 1.0);
        let end = from(33.0, 0.0).placed(50.0, 48.0, degrees, 1.0);
        let at = end.points()[0];
        painter.dot(at.x, at.y, 0.8);
    }
}

pub(super) fn star(painter: &mut Painter) {
    for point in 0..8_u8 {
        let degrees = f32::from(point) * 45.0;
        let long = point % 2 == 0;
        let (reach, width) = if long { (31.0, 6.4) } else { (22.0, 5.0) };
        let dark = from(3.0, 0.0)
            .line(8.5, -width)
            .line(reach, 0.0)
            .shut()
            .placed(50.0, 50.0, degrees, 1.0);
        let light = from(3.0, 0.0)
            .line(8.5, width)
            .line(reach, 0.0)
            .shut()
            .placed(50.0, 50.0, degrees, 1.0);
        painter.shape(&dark, 0.8, 0.95);
        painter.shape(&light, 0.8, 0.22);
        let end = from(reach + 3.0, 0.0).placed(50.0, 50.0, degrees, 1.0);
        let at = end.points()[0];
        painter.dot(at.x, at.y, if long { 1.2 } else { 0.8 });
    }
    flower_eye(painter, (50.0, 50.0), 4.2);
}
