// The large picture on the right: a ship that sails past a harbour, over
// two by three tiles.

use super::{
    super::{
        painter::Painter,
        trace::{closed, curve, from, straight},
    },
    places::{cloud, gull, pennant, sail},
    vase::picture_edge,
};

pub(in super::super) fn harbour(painter: &mut Painter) {
    picture_edge(painter, (200.0, 300.0));
    sky(painter);
    town(painter);
    sea(painter);
    rigging(painter);
    sails(painter);
    hull(painter);
    small_boat(painter);
    for (x, y, size) in [
        (36.0, 100.0, 1.5),
        (50.0, 88.0, 1.1),
        (168.0, 112.0, 1.4),
        (154.0, 98.0, 1.0),
        (178.0, 130.0, 1.0),
    ] {
        gull(painter, (x, y), size);
    }
}

// A heaped cloud drawn as rows of curls over a wash.
fn heaped_cloud(painter: &mut Painter, (x, y): (f32, f32), size: f32) {
    let edge = curve(&[
        (x - 27.0 * size, y),
        (x - 25.0 * size, y - 7.0 * size),
        (x - 16.0 * size, y - 7.6 * size),
        (x - 12.0 * size, y - 14.0 * size),
        (x - 1.0 * size, y - 14.6 * size),
        (x + 4.0 * size, y - 9.0 * size),
        (x + 14.0 * size, y - 10.6 * size),
        (x + 18.0 * size, y - 5.0 * size),
        (x + 28.0 * size, y),
    ]);
    painter.wash(&edge.clone().shut(), 0.32);
    painter.contour(&edge, 1.4);
    for (dx, dy, reach) in [(-15.0, -4.4, 5.0), (-3.0, -8.4, 5.6), (10.0, -5.0, 5.0)] {
        let (cx, cy) = (x + dx * size, y + dy * size);
        painter.faint(
            &from(cx - reach * size, cy)
                .bend(
                    cx - 2.0 * size,
                    cy - 5.0 * size,
                    cx + 1.6 * size,
                    cy - 1.0 * size,
                )
                .bend(
                    cx + 2.4 * size,
                    cy + 2.0 * size,
                    cx - 0.8 * size,
                    cy + 1.0 * size,
                ),
            1.3,
        );
    }
    painter.faint(
        &from(x - 30.0 * size, y + 1.0).line(x + 31.0 * size, y + 0.4),
        1.3,
    );
}

fn sky(painter: &mut Painter) {
    heaped_cloud(painter, (52.0, 46.0), 1.05);
    heaped_cloud(painter, (146.0, 62.0), 1.15);
    cloud(painter, (96.0, 28.0), 1.4);
    cloud(painter, (172.0, 30.0), 1.0);
}

// The town on the horizon: a tower with a lamp, roofs and a mill.
fn town(painter: &mut Painter) {
    let shore = from(17.0, 199.0)
        .bend(30.0, 192.0, 46.0, 194.5)
        .bend(54.0, 196.0, 58.0, 200.0)
        .line(17.0, 200.0)
        .shut();
    painter.shape(&shore, 1.0, 0.7);
    for (x, width, height) in [(20.0, 8.0, 9.0), (30.0, 7.0, 7.0), (40.0, 8.0, 8.0)] {
        let front = straight(&[
            (x, 194.0),
            (x, 194.0 - height),
            (x + width * 0.5, 188.0 - height),
            (x + width, 194.0 - height),
            (x + width, 194.0),
        ])
        .shut();
        painter.wipe(&front);
        painter.shape(&front, 0.9, 0.5);
    }
    let far = from(140.0, 200.0)
        .bend(158.0, 190.0, 183.0, 192.0)
        .line(183.0, 200.0)
        .shut();
    painter.shape(&far, 1.0, 0.62);
    let tower = straight(&[
        (163.0, 193.0),
        (165.4, 160.0),
        (172.6, 160.0),
        (175.0, 193.0),
    ])
    .shut();
    painter.wipe(&tower);
    painter.shape(&tower, 1.2, 0.42);
    for y in [168.0, 176.5, 185.0] {
        painter.contour(&from(164.4, y).line(173.6, y), 2.4);
    }
    let lamp = straight(&[
        (165.4, 160.0),
        (165.4, 153.0),
        (172.6, 153.0),
        (172.6, 160.0),
    ])
    .shut();
    painter.shape(&lamp, 1.0, 0.3);
    let roof = from(163.6, 153.0)
        .bend(168.0, 145.0, 169.0, 141.5)
        .bend(170.0, 145.0, 174.4, 153.0);
    painter.shape(&roof.shut(), 1.0, 1.0);
    for x in [147.0, 154.0] {
        let hut = straight(&[
            (x, 195.0),
            (x, 188.0),
            (x + 3.4, 183.4),
            (x + 6.8, 188.0),
            (x + 6.8, 195.0),
        ]);
        painter.shape(&hut.shut(), 0.9, 0.55);
    }
}

fn sea(painter: &mut Painter) {
    painter.contour(&from(16.0, 200.0).line(184.0, 200.0), 1.2);
    let water = straight(&[(16.0, 200.0), (184.0, 200.0), (184.0, 285.0), (16.0, 285.0)]).shut();
    painter.wash(&water, 0.26);
    for row in 0..12_u8 {
        let depth = f32::from(row);
        let y = 206.0 + depth * 4.2 + depth * depth * 0.22;
        let length = 11.0 + depth * 1.1;
        let mut x = 19.0 + (depth * 7.7) % length;
        while x + length < 184.0 {
            painter.stroke(
                &from(x, y)
                    .bend(
                        x + length * 0.24,
                        y - 1.5 - depth * 0.16,
                        x + length * 0.48,
                        y,
                    )
                    .bend(x + length * 0.7, y + 1.6, x + length * 0.94, y - 0.4),
                [0.7, 1.3 + depth * 0.07, 0.5],
                0.5,
            );
            x += length * 1.24;
        }
    }
}

// The masts' feet and tops, from the bow.
const MASTS: [(f32, f32, f32); 3] = [
    (70.0, 226.0, 122.0),
    (101.0, 226.0, 96.0),
    (130.0, 220.0, 128.0),
];

fn rigging(painter: &mut Painter) {
    for (x, foot, top) in MASTS {
        painter.contour(&from(x, foot).line(x, top), 2.6);
        pennant(painter, (x, top), 1.7);
    }
    painter.contour(&from(52.0, 220.0).line(24.0, 200.0), 2.2);
    for (start, end) in [
        ((70.0, 126.0), (26.0, 201.0)),
        ((70.0, 150.0), (34.0, 207.0)),
        ((101.0, 102.0), (70.0, 130.0)),
        ((101.0, 102.0), (130.0, 134.0)),
        ((130.0, 134.0), (155.0, 204.0)),
        ((130.0, 156.0), (152.0, 208.0)),
    ] {
        painter.faint(&from(start.0, start.1).line(end.0, end.1), 0.9);
    }
    for (x, foot, top) in MASTS {
        for lean in [-9.0, 9.0] {
            painter.faint(&from(x + lean, foot).line(x, top + 34.0), 0.8);
        }
        for step in 0..5_u8 {
            let share = f32::from(step) / 6.0;
            let y = foot - 6.0 - share * 44.0;
            let half = 7.6 * (1.0 - share * 0.8);
            painter.faint(&from(x - half, y).line(x + half, y), 0.6);
        }
    }
}

fn sails(painter: &mut Painter) {
    let jib = from(29.0, 203.0)
        .line(66.0, 144.0)
        .bend(66.0, 180.0, 58.0, 210.0)
        .bend(44.0, 203.0, 29.0, 203.0);
    painter.wipe(&jib);
    painter.shape(&jib, 1.2, 0.34);
    painter.faint(&from(62.0, 156.0).bend(58.0, 186.0, 48.0, 203.0), 0.9);
    for (across, down, tone) in [
        ((60.0, 78.0), (130.0, 147.0), 0.3),
        ((57.0, 81.0), (150.0, 173.0), 0.36),
        ((55.0, 83.0), (176.0, 206.0), 0.44),
        ((91.0, 110.0), (105.0, 124.0), 0.3),
        ((87.0, 113.0), (127.0, 156.0), 0.36),
        ((85.0, 115.0), (159.0, 200.0), 0.46),
        ((122.0, 137.0), (138.0, 156.0), 0.32),
        ((120.0, 139.0), (159.0, 190.0), 0.44),
    ] {
        sail(painter, across, down, tone);
    }
}

fn hull(painter: &mut Painter) {
    let side = from(46.0, 217.0)
        .bend(84.0, 228.0, 118.0, 217.0)
        .line(119.0, 207.0)
        .line(150.0, 199.0)
        .bend(151.0, 224.0, 139.0, 245.0)
        .bend(98.0, 254.0, 60.0, 245.0)
        .bend(49.0, 232.0, 46.0, 217.0);
    painter.wipe(&side);
    painter.shape(&side, 2.2, 0.62);
    painter.contour(&from(49.0, 225.0).bend(98.0, 238.0, 149.0, 214.0), 1.8);
    painter.contour(&from(53.0, 233.0).bend(98.0, 245.0, 146.0, 226.0), 1.4);
    painter.faint(&from(57.0, 240.0).bend(98.0, 250.0, 142.0, 237.0), 1.4);
    painter.contour(&from(120.0, 211.5).line(149.0, 204.5), 1.3);
    for x in [62.0, 74.0, 86.0, 98.0, 110.0, 122.0, 134.0] {
        let sag = 233.6 - (x - 92.0) * (x - 92.0) * 0.0042;
        let port = straight(&[
            (x - 1.9, sag - 2.0),
            (x + 1.9, sag - 2.0),
            (x + 1.9, sag + 1.8),
            (x - 1.9, sag + 1.8),
        ]);
        painter.shape(&port.shut(), 0.8, 1.3);
    }
    for x in [125.0, 132.5, 140.0] {
        let y = 216.6 - (x - 125.0) * 0.26;
        let window = closed(&[(x - 1.8, y), (x, y - 3.4), (x + 1.8, y), (x, y + 2.2)]);
        painter.wipe(&window);
        painter.contour(&window, 0.9);
    }
    // The water it throws up.
    painter.ink(
        &curve(&[
            (38.0, 246.0),
            (52.0, 243.0),
            (70.0, 249.0),
            (98.0, 252.0),
            (126.0, 248.0),
            (148.0, 249.0),
            (166.0, 245.0),
        ]),
        2.4,
    );
    painter.ink(
        &curve(&[
            (42.0, 252.0),
            (62.0, 250.0),
            (86.0, 257.0),
            (120.0, 254.0),
            (150.0, 256.0),
        ]),
        1.7,
    );
    painter.ink(
        &curve(&[(46.0, 243.0), (39.0, 236.0), (32.0, 238.0), (35.0, 242.0)]),
        1.5,
    );
}

fn small_boat(painter: &mut Painter) {
    let boat = from(144.0, 262.0)
        .bend(158.0, 268.0, 175.0, 261.0)
        .bend(172.0, 271.0, 160.0, 271.0)
        .bend(148.0, 271.0, 144.0, 262.0);
    painter.wipe(&boat);
    painter.shape(&boat, 1.4, 0.8);
    painter.contour(&from(158.0, 264.0).line(158.0, 236.0), 1.5);
    let cloth = from(159.4, 237.0)
        .bend(173.0, 248.0, 172.0, 259.0)
        .bend(166.0, 261.0, 159.4, 260.0)
        .shut();
    painter.wipe(&cloth);
    painter.shape(&cloth, 1.1, 0.3);
    painter.ink(
        &curve(&[
            (138.0, 272.0),
            (152.0, 271.0),
            (166.0, 274.0),
            (180.0, 271.0),
        ]),
        1.6,
    );
}
