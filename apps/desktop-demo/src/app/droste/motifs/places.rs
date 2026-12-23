// Things that stand on land and sail on water, each over a strip of ground
// or sea with clouds or birds above.

use super::super::{
    painter::Painter,
    trace::{closed, curve, from, straight},
};

// A strip of sea between `left` and `right`, from `top` down.
pub(super) fn waves(painter: &mut Painter, (left, right): (f32, f32), top: f32, rows: u8) {
    for row in 0..rows {
        let depth = f32::from(row);
        let y = top + depth * 3.4;
        let inset = depth * depth * 0.9;
        let (from_x, to_x) = (left + inset, right - inset);
        let mut x = from_x + (depth * 3.7) % 5.0;
        while x + 6.0 < to_x {
            painter.faint(
                &from(x, y).bend(x + 2.2, y - 1.8, x + 4.6, y).bend(
                    x + 6.6,
                    y + 1.4,
                    x + 8.6,
                    y - 0.4,
                ),
                1.2,
            );
            x += 11.0 + depth;
        }
    }
}

// A small cloud: three bumps on a flat foot.
pub(super) fn cloud(painter: &mut Painter, (x, y): (f32, f32), size: f32) {
    let bumps = from(x - 7.0 * size, y)
        .bend(
            x - 7.5 * size,
            y - 4.0 * size,
            x - 3.0 * size,
            y - 3.4 * size,
        )
        .bend(
            x - 0.5 * size,
            y - 7.6 * size,
            x + 2.6 * size,
            y - 3.4 * size,
        )
        .bend(x + 7.4 * size, y - 4.2 * size, x + 7.6 * size, y);
    painter.faint(&bumps, 1.1);
    painter.faint(
        &from(x - 8.5 * size, y + 0.6).line(x + 9.0 * size, y + 0.4),
        1.0,
    );
}

pub(super) fn gull(painter: &mut Painter, (x, y): (f32, f32), size: f32) {
    painter.ink(
        &from(x - 3.6 * size, y - 1.0 * size)
            .bend(x - 1.4 * size, y - 1.8 * size, x, y + 0.4 * size)
            .bend(
                x + 1.4 * size,
                y - 1.8 * size,
                x + 3.6 * size,
                y - 1.2 * size,
            ),
        0.9,
    );
}

// The ground a house stands on, with grass at its edge.
fn ground(painter: &mut Painter, (left, right): (f32, f32), y: f32) {
    let strip = from(left, y + 1.0)
        .bend(50.0, y - 2.0, right, y + 1.0)
        .bend(right - 8.0, y + 8.0, 50.0, y + 8.6)
        .bend(left + 8.0, y + 8.0, left, y + 1.0);
    painter.wash(&strip, 0.5);
    painter.contour(
        &from(left, y + 1.0).bend(50.0, y - 2.0, right, y + 1.0),
        1.1,
    );
    for step in 0..4_u8 {
        let x = left + 9.0 + f32::from(step) * (right - left - 22.0) / 3.0;
        painter.faint(
            &from(x, y + 5.0).bend(x + 5.0, y + 3.2, x + 10.0, y + 4.8),
            1.1,
        );
    }
}

// A tuft of reeds rooted at (`x`, `y`).
fn reeds(painter: &mut Painter, (x, y): (f32, f32), size: f32) {
    for (lean, height) in [(-3.4, 6.5), (-1.2, 9.5), (1.0, 8.0), (3.4, 5.5)] {
        painter.ink(
            &from(x, y).bend(
                x + lean * 0.3 * size,
                y - height * 0.6 * size,
                x + lean * size,
                y - height * size,
            ),
            1.0,
        );
    }
}

// A round tree on a stem, for the sides of a scene.
pub(super) fn bush(painter: &mut Painter, (x, y): (f32, f32), size: f32) {
    painter.ink(&from(x, y).line(x + 0.3, y - 7.0 * size), 1.4);
    let crown = closed(&[
        (x - 5.0 * size, y - 9.0 * size),
        (x - 3.0 * size, y - 15.0 * size),
        (x + 2.0 * size, y - 16.0 * size),
        (x + 5.4 * size, y - 11.0 * size),
        (x + 2.0 * size, y - 6.4 * size),
        (x - 2.4 * size, y - 6.2 * size),
    ]);
    painter.shape(&crown, 0.9, 0.7);
}

pub(super) fn windmill(painter: &mut Painter) {
    ground(painter, (21.0, 79.0), 69.0);
    let tower = from(42.0, 69.0)
        .bend(45.5, 56.0, 45.0, 44.0)
        .line(55.0, 44.0)
        .bend(54.5, 56.0, 58.0, 69.0)
        .shut();
    painter.wipe(&tower);
    painter.shape(&tower, 1.2, 0.42);
    let cap = from(43.5, 44.5)
        .bend(45.0, 36.5, 50.5, 36.5)
        .bend(56.0, 37.0, 56.5, 44.5)
        .shut();
    painter.shape(&cap, 1.1, 0.95);
    // The gallery around the tower.
    painter.contour(&from(38.5, 57.5).line(61.5, 57.5), 1.2);
    for x in [40.0, 44.5, 49.0, 53.5, 58.0] {
        painter.faint(&from(x, 57.5).line(x, 54.4), 0.9);
    }
    painter.faint(&from(39.0, 54.4).line(61.0, 54.4), 0.8);
    let door = from(47.5, 69.0)
        .line(47.5, 63.5)
        .bend(50.0, 60.5, 52.5, 63.5)
        .line(52.5, 69.0)
        .shut();
    painter.shape(&door, 0.8, 1.1);
    painter.dot(50.0, 49.5, 1.2);
    // Four sails, each a lattice on one side of its arm.
    for arm in 0..4_u8 {
        let degrees = 28.0 + f32::from(arm) * 90.0;
        let place = |trace: super::super::trace::Trace| trace.placed(50.5, 41.5, degrees, 1.0);
        let cloth = place(straight(&[(6.0, 0.6), (28.0, 0.6), (28.0, 6.4), (6.0, 5.4)]).shut());
        painter.wipe(&cloth);
        painter.wash(&cloth, 0.36);
        painter.contour(&cloth, 0.7);
        for bar in 0..5_u8 {
            let x = 9.6 + f32::from(bar) * 3.8;
            painter.faint(&place(straight(&[(x, 0.6), (x, 6.0)])), 0.7);
        }
        painter.faint(&place(straight(&[(6.0, 3.2), (28.0, 3.6)])), 0.6);
        painter.contour(&place(straight(&[(0.0, 0.0), (29.0, 0.0)])), 1.5);
    }
    painter.dot(50.5, 41.5, 2.0);
    reeds(painter, (30.0, 70.5), 0.9);
    bush(painter, (69.0, 70.0), 0.72);
    gull(painter, (30.0, 38.0), 0.9);
    gull(painter, (73.0, 47.0), 0.7);
}

pub(super) fn church(painter: &mut Painter) {
    ground(painter, (20.0, 80.0), 67.0);
    // The nave.
    let roof = straight(&[(47.0, 53.0), (52.0, 44.5), (70.0, 44.5), (74.0, 53.0)]).shut();
    painter.shape(&roof, 1.1, 0.95);
    for step in 0..4_u8 {
        let x = 54.0 + f32::from(step) * 4.6;
        painter.faint(&from(x, 45.5).line(x + 1.2, 52.0), 0.8);
    }
    let nave = straight(&[(48.0, 53.0), (73.0, 53.0), (73.0, 67.5), (48.0, 67.5)]).shut();
    painter.shape(&nave, 1.1, 0.3);
    for x in [54.5, 61.0, 67.5] {
        let window = from(x - 1.4, 64.0)
            .line(x - 1.4, 59.0)
            .bend(x, 56.0, x + 1.4, 59.0)
            .line(x + 1.4, 64.0)
            .shut();
        painter.shape(&window, 0.6, 1.0);
    }
    // The tower with its spire.
    let tower = straight(&[(35.0, 67.5), (35.0, 42.0), (47.5, 42.0), (47.5, 67.5)]).shut();
    painter.wipe(&tower);
    painter.shape(&tower, 1.2, 0.4);
    let spire = from(33.6, 42.0)
        .bend(39.5, 37.0, 41.2, 18.5)
        .bend(43.0, 37.0, 49.0, 42.0)
        .shut();
    painter.shape(&spire, 1.1, 0.9);
    painter.contour(&from(41.2, 19.0).line(41.2, 12.6), 0.9);
    painter.contour(&from(39.2, 15.2).line(43.4, 15.0), 0.9);
    painter.contour(&from(34.4, 51.5).line(48.0, 51.5), 0.9);
    painter.dot(41.2, 47.0, 2.0);
    let door = from(38.6, 67.5)
        .line(38.6, 60.0)
        .bend(41.2, 56.0, 43.8, 60.0)
        .line(43.8, 67.5)
        .shut();
    painter.shape(&door, 0.8, 1.1);
    bush(painter, (27.5, 68.5), 0.8);
    bush(painter, (78.0, 68.0), 0.6);
    cloud(painter, (66.0, 31.0), 0.85);
    gull(painter, (28.0, 34.0), 0.8);
}

pub(super) fn house(painter: &mut Painter) {
    ground(painter, (19.0, 81.0), 67.0);
    // The front with its stepped gable.
    let front = straight(&[
        (31.0, 67.5),
        (31.0, 47.0),
        (34.5, 47.0),
        (34.5, 42.0),
        (38.0, 42.0),
        (38.0, 37.0),
        (41.5, 37.0),
        (41.5, 32.0),
        (47.5, 32.0),
        (47.5, 37.0),
        (51.0, 37.0),
        (51.0, 42.0),
        (54.5, 42.0),
        (54.5, 47.0),
        (58.0, 47.0),
        (58.0, 67.5),
    ])
    .shut();
    let roof = straight(&[(50.0, 37.5), (69.0, 37.5), (76.0, 49.5), (57.0, 49.5)]).shut();
    painter.shape(&roof, 1.1, 0.9);
    let side = straight(&[(58.0, 49.5), (74.5, 49.5), (74.5, 67.5), (58.0, 67.5)]).shut();
    painter.shape(&side, 1.0, 0.7);
    painter.wipe(&front);
    painter.shape(&front, 1.1, 0.26);
    painter.contour(
        &straight(&[(64.0, 38.0), (64.0, 31.0), (68.0, 31.0), (68.0, 38.0)]),
        1.1,
    );
    // Smoke from the chimney.
    painter.faint(
        &curve(&[
            (66.0, 29.5),
            (68.0, 26.5),
            (65.0, 24.0),
            (68.5, 21.0),
            (73.0, 20.5),
        ]),
        1.4,
    );
    for (x, y) in [(36.0, 51.0), (49.5, 51.0), (42.8, 41.0)] {
        let pane = straight(&[(x, y), (x + 4.0, y), (x + 4.0, y + 5.6), (x, y + 5.6)]).shut();
        painter.shape(&pane, 0.6, 1.0);
    }
    let door = from(41.6, 67.5)
        .line(41.6, 60.5)
        .bend(44.5, 57.0, 47.4, 60.5)
        .line(47.4, 67.5)
        .shut();
    painter.shape(&door, 0.8, 1.1);
    for x in [62.0, 69.0] {
        let pane = straight(&[(x, 54.0), (x + 3.6, 54.0), (x + 3.6, 60.0), (x, 60.0)]).shut();
        painter.wipe(&pane);
        painter.contour(&pane, 0.7);
    }
    bush(painter, (25.0, 68.5), 0.95);
    cloud(painter, (37.0, 26.0), 0.7);
}

pub(super) fn tree(painter: &mut Painter) {
    ground(painter, (24.0, 76.0), 70.0);
    let trunk = from(45.0, 71.5)
        .bend(48.5, 60.0, 47.6, 44.0)
        .line(52.6, 44.0)
        .bend(52.0, 60.0, 56.5, 71.5)
        .shut();
    painter.shape(&trunk, 1.1, 0.95);
    // The crown: heaps of leaves, the far ones first.
    let heap = |painter: &mut Painter, x: f32, y: f32, size: f32, tone: f32| {
        let crown = closed(&[
            (x - 9.0 * size, y + 1.0 * size),
            (x - 8.0 * size, y - 5.0 * size),
            (x - 2.0 * size, y - 8.0 * size),
            (x + 4.6 * size, y - 7.2 * size),
            (x + 9.0 * size, y - 2.0 * size),
            (x + 7.0 * size, y + 4.6 * size),
            (x + 0.6 * size, y + 6.0 * size),
            (x - 5.6 * size, y + 5.0 * size),
        ]);
        painter.wipe(&crown);
        painter.shape(&crown, 0.9, tone);
        for (dx, dy) in [
            (-4.0, -1.0),
            (0.4, -4.0),
            (3.8, 0.6),
            (-0.8, 2.4),
            (5.2, -3.0),
        ] {
            let (sx, sy) = (x + dx * size, y + dy * size);
            painter.faint(
                &from(sx - 1.6, sy + 0.5).bend(sx, sy - 1.8, sx + 1.8, sy + 0.4),
                1.2,
            );
        }
    };
    heap(painter, 50.0, 28.5, 1.05, 0.5);
    heap(painter, 36.5, 38.5, 1.0, 0.6);
    heap(painter, 63.5, 37.0, 1.05, 0.72);
    heap(painter, 49.5, 42.0, 1.15, 0.6);
    painter.stroke(
        &curve(&[(46.8, 57.0), (42.0, 50.5), (37.0, 46.0)]),
        [2.2, 1.6, 0.8],
        0.95,
    );
    painter.stroke(
        &curve(&[(52.8, 57.0), (58.0, 50.0), (63.0, 45.0)]),
        [2.2, 1.6, 0.8],
        0.95,
    );
    painter.dot(33.0, 68.0, 1.0);
    reeds(painter, (68.0, 71.5), 0.8);
    gull(painter, (72.0, 24.5), 0.7);
}

// A sail filled by wind from the left: its yard from (`left`, `top`) to
// `right`, its foot at `bottom`.
pub(super) fn sail(
    painter: &mut Painter,
    (left, right): (f32, f32),
    (top, bottom): (f32, f32),
    tone: f32,
) {
    let (width, height) = (right - left, bottom - top);
    let cloth = from(left, top)
        .bend(left + width * 0.5, top + height * 0.12, right, top)
        .bend(
            right + width * 0.3,
            top + height * 0.6,
            right + width * 0.04,
            bottom,
        )
        .bend(
            left + width * 0.6,
            bottom - height * 0.3,
            left - width * 0.08,
            bottom,
        )
        .bend(left + width * 0.22, top + height * 0.5, left, top);
    painter.wipe(&cloth);
    painter.shape(&cloth, 0.9, tone);
    painter.contour(&from(left - 1.2, top).line(right + 1.2, top - 0.2), 1.2);
    for share in [0.34, 0.68] {
        let x = left + width * share;
        painter.faint(
            &from(x, top + height * 0.14).bend(
                x + width * 0.2,
                top + height * 0.5,
                x + width * 0.04,
                bottom - height * 0.18,
            ),
            0.7,
        );
    }
}

// A pennant that streams right from the masthead at (`x`, `y`).
pub(super) fn pennant(painter: &mut Painter, (x, y): (f32, f32), size: f32) {
    let cloth = from(x, y - 1.8 * size)
        .bend(
            x + 5.0 * size,
            y - 4.0 * size,
            x + 9.0 * size,
            y - 1.4 * size,
        )
        .bend(x + 5.0 * size, y - 1.0 * size, x, y + 1.0 * size);
    painter.shape(&cloth, 0.7, 0.9);
}

pub(super) fn ship(painter: &mut Painter) {
    waves(painter, (18.0, 82.0), 71.0, 3);
    for (x, top, foot) in [(37.0, 27.0, 60.0), (51.0, 19.5, 60.0), (65.0, 29.0, 57.0)] {
        painter.contour(&from(x, foot).line(x, top), 1.4);
        pennant(painter, (x, top), 0.75);
    }
    // The bowsprit and the lines from the mastheads.
    painter.contour(&from(29.0, 58.0).line(17.5, 50.5), 1.2);
    painter.faint(&from(37.0, 29.0).line(19.0, 51.0), 0.7);
    painter.faint(&from(51.0, 23.0).line(37.0, 31.0), 0.6);
    painter.faint(&from(51.0, 23.0).line(65.0, 32.0), 0.6);
    painter.faint(&from(65.0, 31.0).line(75.5, 50.0), 0.7);
    sail(painter, (32.0, 41.0), (31.0, 40.0), 0.3);
    sail(painter, (31.0, 42.0), (41.5, 54.5), 0.4);
    sail(painter, (46.0, 55.5), (24.0, 35.0), 0.3);
    sail(painter, (44.5, 56.5), (36.5, 53.5), 0.45);
    sail(painter, (60.5, 69.0), (34.0, 50.0), 0.4);
    let hull = from(27.5, 57.5)
        .bend(45.0, 62.5, 62.0, 57.5)
        .line(62.5, 52.5)
        .line(75.5, 49.5)
        .bend(74.0, 62.0, 68.5, 70.5)
        .bend(50.0, 74.0, 34.0, 70.0)
        .bend(29.0, 64.0, 27.5, 57.5);
    painter.wipe(&hull);
    painter.shape(&hull, 1.3, 0.7);
    painter.contour(&from(29.0, 61.5).bend(50.0, 66.5, 73.5, 57.5), 1.0);
    painter.faint(&from(31.0, 65.5).bend(50.0, 70.0, 71.5, 63.0), 1.0);
    for x in [38.0, 45.0, 52.0, 59.0, 66.0] {
        painter.dot(x, 63.8 - (x - 50.0) * (x - 50.0) * 0.004, 1.0);
    }
    painter.ink(
        &curve(&[
            (24.0, 72.0),
            (34.0, 70.5),
            (50.0, 73.6),
            (66.0, 71.0),
            (78.0, 72.5),
        ]),
        1.5,
    );
    gull(painter, (24.0, 38.0), 0.7);
    gull(painter, (77.0, 40.0), 0.7);
}
