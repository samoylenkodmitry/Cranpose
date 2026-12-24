// The painted border of a slab with lettering: two lines, scrolls with
// leaves in the corners and a flourish in the middle of each long side.

use super::{
    motifs::blade,
    painter::Painter,
    trace::{curve, from, straight},
};

pub(super) fn cartouche(painter: &mut Painter, (width, height): (f32, f32)) {
    let middle = width * 0.5;
    for (from_y, down) in [(0.0, 1.0_f32), (height, -1.0)] {
        for (from_x, right) in [(0.0, 1.0_f32), (width, -1.0)] {
            corner(painter, (from_x, from_y), (right, down));
            let x = |away: f32| from_x + right * away;
            let y = |away: f32| from_y + down * away;
            let gap = 21.0;
            painter.stroke(
                &straight(&[(x(50.0), y(8.5)), (middle - right * gap, y(9.2))]),
                [2.0, 1.4, 1.8],
                0.8,
            );
            painter.stroke(
                &straight(&[(x(58.0), y(13.4)), (middle - right * gap, y(13.0))]),
                [0.8, 0.8, 0.8],
                0.6,
            );
            flourish(painter, (middle, y(11.0)), (right, down));
            if height > 120.0 {
                painter.stroke(
                    &straight(&[(x(8.5), y(50.0)), (x(9.0), height * 0.5)]),
                    [2.0, 1.4, 1.6],
                    0.8,
                );
                painter.stroke(
                    &straight(&[(x(13.4), y(58.0)), (x(13.0), height * 0.5)]),
                    [0.8; 3],
                    0.6,
                );
            }
        }
        painter.dot(middle, from_y + down * 11.0, 2.0);
    }
}

fn corner(painter: &mut Painter, (left, top): (f32, f32), (right, down): (f32, f32)) {
    let at = |x: f32, y: f32| (left + right * x, top + down * y);
    let scroll = [
        at(9.0, 41.0),
        at(8.0, 27.0),
        at(11.5, 13.0),
        at(24.0, 8.5),
        at(33.0, 15.0),
        at(30.0, 24.5),
        at(21.5, 25.0),
        at(20.0, 18.5),
        at(25.0, 17.0),
    ];
    painter.stroke(&curve(&scroll), [1.6, 3.6, 2.4], 0.9);
    painter.stroke(
        &curve(&[at(14.0, 41.0), at(13.0, 30.0), at(16.0, 21.0)]),
        [0.8, 1.2, 0.6],
        0.6,
    );
    blade(
        painter,
        at(30.0, 11.0),
        at(54.0, 14.5),
        (right * down * 2.5, 3.6),
    );
    blade(
        painter,
        at(33.0, 17.0),
        at(47.0, 25.0),
        (right * down * 2.0, 2.6),
    );
    blade(
        painter,
        at(11.0, 36.0),
        at(17.5, 47.0),
        (right * down * -1.5, 2.6),
    );
    for (x, y, size) in [(37.0, 27.5, 1.4), (41.5, 30.0, 1.0), (19.5, 32.0, 1.3)] {
        let (x, y) = at(x, y);
        painter.dot(x, y, size);
    }
}

// Half of the ornament in the middle of a side.
fn flourish(painter: &mut Painter, (x, y): (f32, f32), (right, down): (f32, f32)) {
    let at = |away: f32, inward: f32| (x - right * away, y + down * inward);
    painter.stroke(
        &curve(&[
            at(2.0, 3.0),
            at(8.0, 5.5),
            at(15.0, 1.5),
            at(14.0, -3.5),
            at(9.5, -3.0),
            at(10.5, 0.0),
        ]),
        [1.0, 2.2, 1.4],
        0.85,
    );
    let (start_x, start_y) = at(0.0, 5.0);
    let (tip_x, tip_y) = at(6.0, 13.0);
    let (by_x, by_y) = at(0.0, 11.0);
    painter.ink(&from(start_x, start_y).bend(by_x, by_y, tip_x, tip_y), 1.6);
}
