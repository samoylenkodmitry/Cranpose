// A bowl of fruit and a carnation on its stem.

use super::{
    super::{
        painter::Painter,
        trace::{closed, curve, from, round},
    },
    flowers::blade,
};

pub(super) fn fruit_bowl(painter: &mut Painter) {
    // The bowl on its foot.
    let bowl = from(28.0, 53.0)
        .bend(31.0, 70.0, 46.0, 71.5)
        .line(54.0, 71.5)
        .bend(69.0, 70.0, 72.0, 53.0)
        .bend(50.0, 58.0, 28.0, 53.0);
    painter.shape(&bowl, 1.3, 0.55);
    let foot = from(46.0, 71.5)
        .bend(47.5, 75.0, 41.0, 79.0)
        .line(59.0, 79.0)
        .bend(52.5, 75.0, 54.0, 71.5);
    painter.shape(&foot.shut(), 1.1, 0.6);
    for x in [36.0, 42.5, 50.0, 57.5, 64.0] {
        let lean = (x - 50.0) * 0.28;
        painter.faint(
            &from(x, 57.0).bend(x - lean * 0.3, 64.0, x - lean * 1.6, 69.5),
            1.1,
        );
    }
    let fruit = |painter: &mut Painter, x: f32, y: f32, radius: f32| {
        let skin = round(x, y, radius);
        painter.wipe(&skin);
        painter.shape(&skin, 1.0, 0.45);
        painter.faint(
            &curve(&[
                (x + radius * 0.2, y + radius * 0.7),
                (x + radius * 0.66, y + radius * 0.3),
                (x + radius * 0.7, y - radius * 0.3),
            ]),
            1.4,
        );
        painter.dot(x - radius * 0.15, y - radius * 0.55, 0.6);
    };
    blade(painter, (50.0, 38.0), (39.0, 25.0), (2.0, 2.8));
    blade(painter, (52.0, 38.0), (62.0, 24.0), (-2.0, 2.8));
    fruit(painter, 50.5, 37.0, 8.4);
    fruit(painter, 38.0, 47.5, 8.0);
    fruit(painter, 62.0, 47.0, 8.0);
    fruit(painter, 50.0, 49.5, 7.6);
    // Grapes hang over the rim.
    for (x, y) in [
        (68.5, 54.0),
        (72.0, 56.5),
        (68.5, 58.5),
        (71.5, 61.0),
        (69.5, 64.0),
    ] {
        painter.dot(x, y, 1.9);
    }
}

pub(super) fn carnation(painter: &mut Painter) {
    painter.ink(
        &curve(&[(47.0, 84.0), (49.5, 68.0), (50.5, 52.0), (50.0, 42.0)]),
        1.6,
    );
    // The cup under the petals.
    let cup = from(45.5, 34.5)
        .bend(46.0, 44.0, 50.0, 45.5)
        .bend(54.0, 44.0, 54.5, 34.5)
        .bend(50.0, 37.0, 45.5, 34.5);
    painter.shape(&cup, 1.1, 0.8);
    for petal in 0..9_u8 {
        let degrees = -74.0 + f32::from(petal) * 18.5;
        let shape = from(-0.8, -2.0)
            .line(-3.9, -20.0)
            .bend(-2.6, -23.6, -1.6, -20.6)
            .bend(0.0, -25.0, 1.4, -20.8)
            .bend(2.6, -23.6, 3.7, -19.8)
            .line(0.8, -2.0)
            .shut()
            .placed(50.0, 36.0, degrees, 1.0);
        painter.wipe(&shape);
        painter.shape(&shape, 0.8, 0.45);
        painter.faint(
            &from(0.0, -7.0)
                .line(0.0, -17.0)
                .placed(50.0, 36.0, degrees, 1.0),
            0.9,
        );
    }
    blade(painter, (49.5, 71.0), (31.0, 56.0), (4.0, 2.2));
    blade(painter, (50.0, 69.0), (68.0, 55.0), (-4.0, 2.2));
    blade(painter, (48.5, 79.0), (33.0, 72.0), (3.0, 2.0));
    blade(painter, (49.0, 78.0), (64.0, 72.0), (-3.0, 2.0));
    // Two buds.
    for (stem, bud) in [
        ([(50.5, 60.0), (57.0, 52.0), (62.0, 46.0)], (62.5, 45.0)),
        ([(50.0, 62.0), (42.0, 53.0), (38.0, 47.0)], (37.5, 46.0)),
    ] {
        painter.ink(&curve(&stem), 1.1);
        let (x, y) = bud;
        let shape = closed(&[(x - 2.4, y), (x, y - 5.4), (x + 2.4, y), (x, y + 2.2)]);
        painter.shape(&shape, 0.9, 0.8);
    }
}
