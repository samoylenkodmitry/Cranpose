// The large picture on the left: a vase of flowers over two by three tiles.

use super::{
    super::{
        painter::Painter,
        trace::{curve, from, round, straight},
    },
    flowers::{blade, corolla, flower_eye, tulip_head},
};

// The double line around a large picture, a brush's width in from its edge.
pub(super) fn picture_edge(painter: &mut Painter, (width, height): (f32, f32)) {
    for (inset, line, tone) in [(9.0, 1.9, 0.85), (13.5, 0.9, 0.6)] {
        let (right, bottom) = (width - inset, height - inset);
        let mut runs = [
            straight(&[(inset, inset), (width * 0.5, inset + 0.7), (right, inset)]),
            straight(&[(right, inset), (right - 0.8, height * 0.5), (right, bottom)]),
            straight(&[
                (right, bottom),
                (width * 0.5, bottom - 0.6),
                (inset, bottom),
            ]),
            straight(&[(inset, bottom), (inset + 0.7, height * 0.5), (inset, inset)]),
        ];
        for run in &mut runs {
            painter.stroke(run, [line, 0.75 * line, 1.15 * line], tone);
        }
    }
}

pub(in super::super) fn vase(painter: &mut Painter) {
    picture_edge(painter, (200.0, 300.0));
    ledge(painter);
    stems(painter);
    leaves(painter);
    // The flowers, those at the back first.
    flower(painter, (62.0, 128.0), (4.6, 21.0, 5.0), (10, 5.0));
    flower(painter, (140.0, 134.0), (4.6, 20.0, 5.0), (10, 12.0));
    fan(painter, (158.0, 106.0), 52.0);
    tulip_head(painter, (54.0, 92.0), -20.0, 1.75);
    tulip_head(painter, (146.0, 76.0), 24.0, 1.7);
    tulip_head(painter, (34.0, 133.0), -52.0, 1.45);
    tulip_head(painter, (171.0, 146.0), 66.0, 1.45);
    flower(painter, (100.0, 62.0), (8.0, 33.0, 6.0), (16, 0.0));
    flower(painter, (101.0, 118.0), (7.0, 27.0, 6.0), (12, 9.0));
    flower(painter, (79.0, 153.0), (3.6, 15.0, 4.4), (8, 20.0));
    flower(painter, (124.0, 157.0), (3.6, 15.0, 4.4), (8, 0.0));
    urn(painter);
    small_moth(painter, (37.0, 40.0));
    for (x, y) in [
        (24.0, 62.0),
        (29.0, 68.0),
        (176.0, 40.0),
        (171.0, 34.0),
        (164.0, 38.0),
        (22.0, 104.0),
        (181.0, 98.0),
    ] {
        painter.dot(x, y, 1.5);
    }
}

// The table under the vase: a slab with a turned edge.
fn ledge(painter: &mut Painter) {
    let top = straight(&[(17.0, 262.0), (183.0, 262.0), (183.0, 271.0), (17.0, 271.0)]).shut();
    painter.shape(&top, 1.3, 0.5);
    let front = straight(&[(24.0, 271.0), (176.0, 271.0), (176.0, 284.0), (24.0, 284.0)]).shut();
    painter.shape(&front, 1.1, 0.95);
    for step in 0..14_u8 {
        let x = 32.0 + f32::from(step) * 10.6;
        painter.contour(&from(x, 273.0).bend(x + 3.0, 278.0, x, 283.0), 1.2);
    }
}

fn stems(painter: &mut Painter) {
    for (points, width) in [
        ([(98.0, 192.0), (97.0, 140.0), (100.0, 74.0)], 2.2),
        ([(94.0, 192.0), (76.0, 140.0), (56.0, 94.0)], 2.0),
        ([(104.0, 192.0), (126.0, 134.0), (146.0, 78.0)], 2.0),
        ([(90.0, 192.0), (62.0, 158.0), (36.0, 134.0)], 1.9),
        ([(108.0, 192.0), (140.0, 164.0), (170.0, 147.0)], 1.9),
        ([(106.0, 192.0), (136.0, 146.0), (156.0, 112.0)], 1.7),
        ([(92.0, 190.0), (76.0, 158.0), (63.0, 134.0)], 1.7),
    ] {
        painter.ink(&curve(&points), width);
    }
    // Sprigs with berries that hang over the vase's sides.
    for (points, side) in [
        ([(86.0, 190.0), (48.0, 176.0), (30.0, 206.0)], -1.0_f32),
        ([(114.0, 190.0), (152.0, 178.0), (171.0, 210.0)], 1.0),
    ] {
        let sprig = curve(&points);
        painter.ink(&sprig, 1.6);
        for (index, at) in sprig.points().iter().enumerate().skip(5) {
            if index % 2 == 1 {
                let out = 3.0 + (index % 4) as f32;
                painter.dot(at.x + side * out, at.y + 4.0, 1.7);
                painter.faint(&from(at.x, at.y).line(at.x + side * out, at.y + 4.0), 0.9);
            }
        }
    }
}

fn leaves(painter: &mut Painter) {
    for (root, tip, bend) in [
        ((92.0, 188.0), (24.0, 168.0), (10.0, 7.0)),
        ((108.0, 188.0), (180.0, 176.0), (-10.0, 7.0)),
        ((94.0, 184.0), (44.0, 116.0), (8.0, 7.5)),
        ((106.0, 184.0), (166.0, 122.0), (-8.0, 7.0)),
        ((98.0, 182.0), (76.0, 96.0), (-8.0, 7.0)),
        ((102.0, 182.0), (126.0, 92.0), (8.0, 7.0)),
        ((96.0, 186.0), (56.0, 190.0), (8.0, 6.0)),
        ((104.0, 186.0), (146.0, 194.0), (-8.0, 6.0)),
    ] {
        blade(painter, root, tip, bend);
    }
}

fn flower(
    painter: &mut Painter,
    (x, y): (f32, f32),
    (inner, outer, width): (f32, f32, f32),
    petals: (u16, f32),
) {
    painter.wipe(&round(x, y, outer * 0.86));
    corolla(painter, (x, y), (inner, outer, width), petals);
    corolla(
        painter,
        (x, y),
        (inner, outer * 0.64, width * 0.8),
        (petals.0, petals.1 + 180.0 / f32::from(petals.0)),
    );
    flower_eye(painter, (x, y), inner * 1.05);
}

// A carnation seen from the side, turned by `degrees`.
fn fan(painter: &mut Painter, (x, y): (f32, f32), degrees: f32) {
    for petal in 0..9_u8 {
        let turn = degrees - 78.0 + f32::from(petal) * 19.5;
        let shape = from(-1.0, 0.0)
            .line(-5.4, -24.0)
            .bend(-3.6, -29.5, -2.0, -25.6)
            .bend(0.0, -31.0, 2.0, -25.6)
            .bend(3.6, -29.5, 5.2, -23.6)
            .line(1.0, 0.0)
            .shut()
            .placed(x, y, turn, 1.0);
        painter.wipe(&shape);
        painter.shape(&shape, 0.9, 0.36);
        painter.faint(
            &from(0.0, -6.0).line(0.0, -21.0).placed(x, y, turn, 1.0),
            0.9,
        );
    }
    let cup = from(-5.0, -5.0)
        .bend(-5.0, 6.0, 0.0, 9.0)
        .bend(5.0, 6.0, 5.0, -5.0)
        .bend(0.0, -8.5, -5.0, -5.0)
        .placed(x, y, degrees, 1.0);
    painter.wipe(&cup);
    painter.shape(&cup, 1.2, 0.9);
}

// The vase: a round belly on a foot, with two scrolled handles.
fn urn(painter: &mut Painter) {
    for side in [-1.0_f32, 1.0] {
        let at = |x: f32| 100.0 + side * x;
        let handle = curve(&[
            (at(17.0), 201.0),
            (at(33.0), 194.0),
            (at(47.0), 203.0),
            (at(46.0), 219.0),
            (at(36.0), 228.0),
        ]);
        painter.stroke(&handle, [4.6, 5.6, 3.4], 0.7);
        painter.ink(
            &curve(&[
                (at(46.0), 205.0),
                (at(53.0), 199.0),
                (at(56.0), 205.0),
                (at(51.0), 208.0),
            ]),
            1.8,
        );
    }
    let belly = from(83.0, 199.0)
        .bend(84.0, 206.0, 74.0, 211.0)
        .bend(58.0, 220.0, 66.0, 235.0)
        .bend(75.0, 247.0, 91.0, 250.0)
        .line(109.0, 250.0)
        .bend(125.0, 247.0, 134.0, 235.0)
        .bend(142.0, 220.0, 126.0, 211.0)
        .bend(116.0, 206.0, 117.0, 199.0)
        .shut();
    painter.wipe(&belly);
    painter.shape(&belly, 2.0, 0.42);
    let foot = from(91.0, 250.0)
        .bend(93.0, 256.0, 80.0, 262.0)
        .line(120.0, 262.0)
        .bend(107.0, 256.0, 109.0, 250.0)
        .shut();
    painter.wipe(&foot);
    painter.shape(&foot, 1.7, 0.75);
    let lip = from(77.0, 193.0)
        .bend(100.0, 188.5, 123.0, 193.0)
        .bend(124.0, 199.5, 118.0, 200.5)
        .bend(100.0, 204.0, 82.0, 200.5)
        .bend(76.0, 199.5, 77.0, 193.0);
    painter.wipe(&lip);
    painter.shape(&lip, 1.7, 0.62);
    // Bands, a flower and scrolls painted on the belly.
    painter.contour(&from(74.0, 211.5).bend(100.0, 217.0, 126.0, 211.5), 1.4);
    painter.contour(&from(68.0, 238.0).bend(100.0, 245.5, 132.0, 238.0), 1.4);
    for step in 0..9_u8 {
        let x = 76.0 + f32::from(step) * 6.0;
        let sag = 3.6 - (x - 100.0) * (x - 100.0) * 0.006;
        painter.dot(x, 240.0 + sag + 1.4, 1.2);
    }
    corolla(painter, (100.0, 227.0), (2.6, 11.0, 3.8), (8, 0.0));
    painter.dot(100.0, 227.0, 2.3);
    for side in [-1.0_f32, 1.0] {
        let at = |x: f32| 100.0 + side * x;
        painter.ink(
            &curve(&[
                (at(12.0), 230.0),
                (at(20.0), 234.0),
                (at(27.0), 228.0),
                (at(24.0), 221.0),
                (at(18.5), 223.0),
                (at(20.0), 227.0),
            ]),
            1.7,
        );
    }
}

fn small_moth(painter: &mut Painter, (x, y): (f32, f32)) {
    for (degrees, length) in [(-52.0, 11.5), (-128.0, 11.5), (34.0, 8.5), (146.0, 8.5)] {
        let wing = from(1.0, 0.0)
            .bend(length * 0.4, -5.4, length, -2.2)
            .bend(length * 1.1, 3.0, 1.0, 0.0)
            .placed(x, y, degrees, 1.0);
        painter.shape(&wing, 1.0, 0.6);
    }
    painter.ink(&from(x, y - 5.0).line(x, y + 6.0), 1.7);
    painter.ink(
        &from(x, y - 5.0).bend(x - 1.0, y - 10.0, x - 5.0, y - 11.5),
        0.8,
    );
    painter.ink(
        &from(x, y - 5.0).bend(x + 1.0, y - 10.0, x + 5.0, y - 11.5),
        0.8,
    );
}
