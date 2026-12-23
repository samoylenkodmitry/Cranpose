// Animals of the air and the water.

use super::{
    super::{
        painter::Painter,
        trace::{closed, curve, from},
    },
    flowers::blade,
    places::waves,
};

pub(super) fn bird(painter: &mut Painter) {
    // The branch it sits on.
    painter.ink(
        &curve(&[(18.0, 73.0), (36.0, 69.5), (54.0, 70.5), (82.0, 62.0)]),
        2.2,
    );
    blade(painter, (30.0, 70.5), (19.0, 60.0), (2.0, 3.0));
    blade(painter, (66.0, 68.0), (77.0, 76.0), (2.0, 3.0));
    blade(painter, (72.0, 66.0), (80.0, 53.0), (2.0, 2.6));
    painter.ink(&from(47.0, 63.0).line(46.0, 70.0), 1.3);
    painter.ink(&from(52.0, 63.0).line(52.5, 70.4), 1.3);
    let tail = from(60.0, 53.0)
        .line(80.0, 47.5)
        .line(79.5, 52.0)
        .line(82.0, 54.0)
        .bend(70.0, 59.0, 58.0, 60.0)
        .shut();
    painter.shape(&tail, 1.0, 0.85);
    painter.faint(&from(62.0, 56.0).line(79.0, 52.0), 1.0);
    let body = from(30.0, 34.5)
        .bend(34.5, 25.5, 42.0, 29.0)
        .bend(47.5, 32.0, 50.0, 40.0)
        .bend(60.0, 44.0, 63.0, 54.5)
        .bend(57.0, 65.0, 46.0, 64.0)
        .bend(33.5, 61.0, 33.0, 46.0)
        .bend(33.0, 40.0, 30.0, 34.5);
    painter.wipe(&body);
    painter.shape(&body, 1.3, 0.34);
    // The wing: three rows of feathers.
    let wing = from(43.0, 42.0)
        .bend(56.0, 43.0, 70.0, 55.5)
        .bend(56.0, 60.5, 47.0, 56.0)
        .bend(40.5, 50.0, 43.0, 42.0);
    painter.wipe(&wing);
    painter.shape(&wing, 1.2, 0.72);
    painter.ink(&curve(&[(44.5, 47.0), (53.0, 48.5), (66.0, 55.0)]), 1.1);
    painter.ink(&curve(&[(46.0, 51.5), (53.0, 53.0), (62.0, 56.5)]), 1.1);
    for (x, y) in [
        (38.0, 47.0),
        (37.5, 52.0),
        (41.0, 56.0),
        (45.5, 60.0),
        (39.5, 42.0),
    ] {
        painter.faint(&from(x - 1.4, y).bend(x, y + 1.6, x + 1.6, y + 0.2), 1.0);
    }
    let beak = from(30.6, 33.0).line(23.5, 36.0).line(31.0, 37.0).shut();
    painter.shape(&beak, 0.9, 1.1);
    painter.dot(36.8, 32.6, 1.25);
    // A crest.
    painter.ink(&curve(&[(38.5, 28.0), (42.5, 23.5), (46.5, 23.5)]), 1.1);
    painter.ink(&curve(&[(41.0, 29.0), (45.5, 26.5), (49.0, 27.5)]), 1.1);
}

pub(super) fn fish(painter: &mut Painter) {
    let tail = from(65.0, 47.5)
        .bend(73.0, 43.0, 79.5, 35.5)
        .bend(76.5, 47.0, 80.0, 59.0)
        .bend(73.0, 54.0, 65.0, 51.5)
        .shut();
    painter.shape(&tail, 1.1, 0.7);
    for y in [42.0, 47.5, 53.0] {
        painter.faint(&from(68.5, 49.0).line(77.0, y), 0.9);
    }
    let top_fin = from(38.0, 39.5)
        .bend(46.0, 25.0, 58.0, 31.5)
        .bend(56.0, 38.0, 58.5, 42.5)
        .shut();
    painter.shape(&top_fin, 1.0, 0.65);
    for (x, y) in [(46.0, 32.5), (50.5, 31.5), (55.0, 32.5)] {
        painter.faint(&from(x - 1.5, 39.0).line(x, y), 0.8);
    }
    let lower_fin = from(44.0, 60.0)
        .bend(47.0, 68.0, 55.0, 69.0)
        .bend(54.0, 62.0, 56.0, 57.5)
        .shut();
    painter.shape(&lower_fin, 1.0, 0.65);
    let body = from(20.0, 49.5)
        .bend(34.0, 33.0, 52.0, 39.5)
        .bend(61.0, 43.5, 67.0, 47.0)
        .line(67.0, 52.0)
        .bend(58.0, 58.0, 49.0, 60.5)
        .bend(33.0, 63.0, 20.0, 49.5);
    painter.wipe(&body);
    painter.shape(&body, 1.3, 0.34);
    painter.ink(&curve(&[(34.5, 40.5), (38.5, 49.0), (34.5, 58.0)]), 1.4);
    painter.dot(28.0, 47.0, 1.7);
    painter.ink(&curve(&[(20.5, 50.0), (24.0, 51.5), (27.0, 51.0)]), 0.9);
    // Scales, in rows that close up toward the tail.
    for row in 0..5_u8 {
        for column in 0..7_u8 {
            let x = 41.5 + f32::from(column) * 3.7 + if row % 2 == 0 { 0.0 } else { 1.8 };
            let spread = 1.0 - (x - 41.5) * 0.026;
            let y = 49.6 + (f32::from(row) - 2.0) * 3.7 * spread;
            if x < 64.0 {
                painter.faint(
                    &from(x - 1.1, y - 1.6 * spread).bend(x + 1.6, y, x - 1.1, y + 1.6 * spread),
                    0.9,
                );
            }
        }
    }
    let side_fin = from(41.0, 51.0)
        .bend(48.0, 50.0, 52.0, 56.0)
        .bend(45.0, 57.5, 41.0, 51.0);
    painter.wipe(&side_fin);
    painter.shape(&side_fin, 0.9, 0.7);
    waves(painter, (26.0, 76.0), 74.0, 1);
    waves(painter, (30.0, 74.0), 26.5, 1);
}

pub(super) fn dolphin(painter: &mut Painter) {
    waves(painter, (19.0, 81.0), 69.0, 3);
    let tail = from(70.0, 56.5)
        .bend(73.0, 63.0, 69.0, 70.0)
        .bend(76.0, 67.5, 77.0, 63.0)
        .bend(80.5, 63.5, 85.0, 59.5)
        .bend(77.0, 58.0, 75.0, 54.0)
        .shut();
    painter.shape(&tail, 1.1, 0.85);
    let back_fin = from(47.0, 33.0)
        .bend(54.0, 23.5, 61.0, 22.5)
        .bend(58.0, 29.0, 60.5, 36.0)
        .shut();
    painter.shape(&back_fin, 1.1, 0.8);
    let body = from(17.5, 55.0)
        .bend(24.0, 51.0, 26.5, 45.0)
        .bend(33.0, 31.5, 50.0, 32.0)
        .bend(70.0, 33.0, 75.5, 56.0)
        .line(70.0, 58.0)
        .bend(63.0, 47.5, 50.0, 48.5)
        .bend(39.0, 50.0, 33.0, 55.5)
        .bend(27.0, 60.0, 21.0, 59.0)
        .bend(23.5, 57.5, 24.0, 56.5)
        .bend(20.0, 57.0, 17.5, 55.0);
    painter.wipe(&body);
    painter.shape(&body, 1.4, 0.4);
    // The dark back.
    let back = from(26.5, 45.0)
        .bend(33.0, 31.5, 50.0, 32.0)
        .bend(70.0, 33.0, 75.5, 56.0)
        .bend(66.0, 39.5, 50.0, 39.0)
        .bend(35.0, 38.5, 26.5, 45.0);
    painter.wash(&back, 0.8);
    for (x, y) in [(40.0, 44.5), (47.0, 42.8), (54.0, 43.0), (61.0, 45.8)] {
        painter.faint(
            &from(x - 2.0, y + 0.8).bend(x + 0.6, y - 1.0, x + 3.0, y + 0.6),
            1.0,
        );
    }
    let flipper = from(40.0, 49.5)
        .bend(39.0, 58.0, 45.5, 64.0)
        .bend(47.5, 56.0, 47.0, 48.5)
        .shut();
    painter.wipe(&flipper);
    painter.shape(&flipper, 1.1, 0.8);
    painter.dot(29.5, 49.2, 1.5);
    painter.ink(&curve(&[(18.5, 55.2), (24.5, 54.6), (28.5, 53.0)]), 0.9);
    for (x, y, size) in [(24.0, 65.0, 1.0), (30.0, 63.5, 0.7), (78.0, 73.0, 0.9)] {
        painter.dot(x, y, size);
    }
}

pub(super) fn swan(painter: &mut Painter) {
    waves(painter, (18.0, 82.0), 68.5, 3);
    let body = from(37.5, 55.0)
        .bend(50.0, 46.0, 62.0, 48.0)
        .bend(73.0, 48.0, 82.0, 41.0)
        .bend(81.0, 55.0, 74.0, 62.5)
        .bend(58.0, 71.5, 41.0, 67.0)
        .bend(33.0, 62.0, 37.5, 55.0);
    painter.shape(&body, 1.3, 0.26);
    // The raised wing.
    let wing = from(46.0, 57.0)
        .bend(53.0, 38.0, 74.0, 35.5)
        .bend(71.5, 41.0, 76.5, 42.0)
        .bend(71.0, 46.0, 73.5, 49.0)
        .bend(67.0, 51.5, 68.0, 55.0)
        .bend(57.0, 61.0, 46.0, 57.0);
    painter.wipe(&wing);
    painter.shape(&wing, 1.2, 0.5);
    for bend in [
        [(50.0, 55.5), (57.0, 45.0), (71.0, 39.0)],
        [(52.0, 57.0), (60.0, 49.0), (72.5, 44.5)],
        [(54.0, 58.0), (61.0, 53.0), (69.5, 50.0)],
    ] {
        painter.ink(&curve(&bend), 1.1);
    }
    // The neck is one stroke of the glaze between two lines.
    let neck = from(38.0, 60.0)
        .bend(31.0, 52.0, 37.0, 42.0)
        .bend(43.0, 34.0, 38.0, 29.5)
        .bend(32.0, 26.0, 28.5, 32.0)
        .bend(29.5, 34.0, 32.5, 33.0)
        .bend(36.0, 34.0, 32.0, 40.0)
        .bend(23.0, 52.0, 34.0, 64.0)
        .shut();
    painter.wipe(&neck);
    painter.shape(&neck, 1.2, 0.24);
    let beak = from(29.0, 30.6)
        .bend(24.0, 32.0, 22.5, 37.5)
        .bend(27.0, 36.6, 30.0, 34.0)
        .shut();
    painter.shape(&beak, 0.9, 1.2);
    painter.dot(33.2, 30.4, 1.1);
    painter.ink(
        &curve(&[(28.0, 67.0), (42.0, 69.5), (60.0, 70.5), (80.0, 65.0)]),
        1.5,
    );
    for (x, lean) in [(24.0, -2.0), (27.0, 1.0)] {
        painter.ink(&from(x, 68.0).bend(x, 60.0, x + lean, 53.0), 1.1);
        painter.dot(x + lean, 51.6, 1.2);
    }
}

pub(super) fn butterfly(painter: &mut Painter) {
    for side in [-1.0_f32, 1.0] {
        let at = |x: f32, y: f32| (50.0 + side * x, y);
        let wing = |points: &[(f32, f32)]| {
            closed(&points.iter().map(|&(x, y)| at(x, y)).collect::<Vec<_>>())
        };
        let upper = wing(&[
            (1.8, 47.0),
            (9.0, 35.0),
            (21.0, 27.5),
            (28.5, 30.5),
            (26.0, 41.5),
            (17.0, 49.0),
            (7.0, 51.0),
        ]);
        painter.shape(&upper, 1.2, 0.45);
        let lower = wing(&[
            (1.8, 52.0),
            (12.0, 53.0),
            (20.0, 58.0),
            (18.5, 68.0),
            (12.0, 71.5),
            (6.0, 64.0),
        ]);
        painter.shape(&lower, 1.2, 0.62);
        let spot = wing(&[(18.0, 36.0), (21.5, 33.5), (24.0, 36.5), (20.6, 40.0)]);
        painter.wipe(&spot);
        painter.contour(&spot, 0.9);
        let eye = wing(&[(11.0, 60.0), (14.0, 58.5), (15.6, 62.0), (12.4, 64.0)]);
        painter.wipe(&eye);
        painter.contour(&eye, 0.9);
        for (x, y) in [(15.0, 41.0), (9.5, 43.0), (24.5, 32.0)] {
            let from_point = at(3.0, 48.0);
            let to = at(x, y);
            painter.faint(&from(from_point.0, from_point.1).line(to.0, to.1), 0.8);
        }
        let root = at(0.6, 40.0);
        let (bend, tip) = (at(3.0, 30.0), at(8.5, 26.5));
        painter.ink(
            &from(root.0, root.1).bend(bend.0, bend.1, tip.0, tip.1),
            0.9,
        );
        painter.dot(tip.0, tip.1, 1.1);
    }
    let body = closed(&[
        (50.0, 39.0),
        (52.2, 45.0),
        (51.6, 58.0),
        (50.0, 66.0),
        (48.4, 58.0),
        (47.8, 45.0),
    ]);
    painter.wipe(&body);
    painter.shape(&body, 1.0, 1.2);
}
